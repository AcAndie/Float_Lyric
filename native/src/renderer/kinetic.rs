use super::text_cache::{CachedLayout, TextLayoutCache, TextStyleKind};
use super::{rgba, word_transform, RenderSnapshot};
use crate::lrc::LyricWordBubble;
use std::collections::{HashMap, HashSet};
use windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1RadialGradientBrush, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_PRIMITIVE_BLEND_ADD,
    D2D1_PRIMITIVE_BLEND_SOURCE_OVER,
};

const P_ENTER: f32 = 0.28;
const P_EXIT: f32 = 0.75;
const MID_SPAN: f32 = P_EXIT - P_ENTER;
const EXIT_SPAN: f32 = 0.36;
const ORB_ENTRY_THRESHOLD: f32 = 0.74;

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

#[derive(Clone, Copy)]
struct WordImpact {
    /// Elapsed seconds since the glowing orb entered this word
    hit_age: f32,
}

#[derive(Clone, Copy)]
struct SmoothedOffset {
    dx: f32,
    dy: f32,
}

pub struct ActiveWordPos {
    pub id: u64,
    pub x: f32,
    pub y: f32,
    pub opacity: f32,
    pub scale: f32,
    pub rot_deg: f32,
    pub is_active: bool,
    pub emphasis: f32,
    /// 0.0 before orb enters -> smooth 0..1 energy activation after orb enters
    pub orb_energy: f32,
    /// Brief 0..1 radiant flash peak right as the orb merges into the word
    pub impact_flash: f32,
    pub word_idx: usize,
    pub line_index: usize,
    pub base_x: f32,
    pub base_y: f32,
    /// Post-hit target scale reserved for edge clamping so blooming words expand cleanly in place
    pub reserve_scale: f32,
}

pub struct PreparedKineticFrame {
    pub visible_positions: Vec<ActiveWordPos>,
    pub word_layouts: Vec<(usize, CachedLayout)>,
    pub active_word_idx: Option<usize>,
    pub active_pos: Option<(u64, f32, f32)>,
    pub active_emphasis: f32,
    pub active_impact_flash: f32,
}

pub struct KineticState {
    orb_x: f32,
    orb_y: f32,
    last_active_id: u64,
    slide_from_x: f32,
    slide_from_y: f32,
    slide_progress: f32,
    orb_flight_dur: f32,
    impact_triggered_for_active: bool,
    /// Smoothly adapted speech/rap density multiplier (`1.0` slow song .. `1.65` fast continuous speech)
    cadence_mult: f32,
    word_impacts: HashMap<u64, WordImpact>,
    word_offsets: HashMap<u64, SmoothedOffset>,
    trail: Vec<TrailPoint>,
    sparks: Vec<BurstSpark>,
    ripples: Vec<BurstRipple>,
    rng_state: u32,
}

fn ease_in_out_cubic(t: f32) -> f32 {
    let u = t.clamp(0.0, 1.0);
    if u < 0.5 {
        4.0 * u * u * u
    } else {
        1.0 - (-2.0 * u + 2.0).powi(3) * 0.5
    }
}

impl KineticState {
    pub fn new(init_x: f32, init_y: f32) -> Self {
        Self {
            orb_x: init_x,
            orb_y: init_y,
            last_active_id: 0,
            slide_from_x: init_x,
            slide_from_y: init_y,
            slide_progress: 1.0,
            orb_flight_dur: 0.12,
            impact_triggered_for_active: true,
            cadence_mult: 1.0,
            word_impacts: HashMap::with_capacity(48),
            word_offsets: HashMap::with_capacity(48),
            trail: Vec::with_capacity(28),
            sparks: Vec::with_capacity(28),
            ripples: Vec::with_capacity(12),
            rng_state: 0x9E37_79B9,
        }
    }

    pub fn clear(&mut self) {
        self.last_active_id = 0;
        self.slide_progress = 1.0;
        self.impact_triggered_for_active = true;
        self.cadence_mult = 1.0;
        self.word_impacts.clear();
        self.word_offsets.clear();
        self.trail.clear();
        self.sparks.clear();
        self.ripples.clear();
    }

    pub fn has_active_particles(&self) -> bool {
        !self.trail.is_empty()
            || !self.ripples.is_empty()
            || !self.sparks.is_empty()
            || self.slide_progress < 0.99
            || self.word_impacts.values().any(|imp| imp.hit_age < 0.38)
    }

    fn next_rand(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        (x as f32) / (u32::MAX as f32)
    }

    fn trigger_launch_fx(&mut self, x: f32, y: f32, fx_scale: f32, emphasis: f32) {
        let em_norm = ((emphasis - 0.76) / (1.38 - 0.76)).clamp(0.0, 1.0);
        self.ripples.push(BurstRipple {
            x,
            y,
            radius: (4.0 + em_norm * 2.5) * fx_scale,
            max_radius: (28.0 + em_norm * 20.0) * fx_scale,
            alpha: 0.36 + em_norm * 0.24,
        });

        let base_count = if em_norm > 0.65 {
            6
        } else if em_norm > 0.25 {
            4
        } else {
            2
        };
        let count = if fx_scale < 0.7 {
            (base_count - 1).max(2)
        } else {
            base_count
        };
        for _ in 0..count {
            let r1 = self.next_rand();
            let r2 = self.next_rand();
            let r3 = self.next_rand();
            let r4 = self.next_rand();
            let angle = -std::f32::consts::FRAC_PI_2 + (r1 - 0.5) * std::f32::consts::PI * 1.45;
            let speed = (18.0 + r2 * (34.0 + em_norm * 22.0)) * fx_scale;
            self.sparks.push(BurstSpark {
                x,
                y,
                vx: angle.cos() * speed,
                vy: angle.sin() * speed - (8.0 + em_norm * 6.0) * fx_scale,
                life: 0.0,
                max_life: 0.30 + r3 * (0.24 + em_norm * 0.12),
                size: (0.95 + r4 * (1.0 + em_norm * 0.6)) * fx_scale.max(0.65),
            });
        }
    }

    /// Computes phase durations `(lead_dur, mid_dur, exit_dur)` for the C¹-smooth 3-zone choreography.
    /// `cadence_mult` (`1.0..=1.65`) smoothly accelerates drift during rapid speech/rap so words
    /// stay generously spaced through both transitions of the middle 1/2 reading zone.
    pub fn kinetic_zone_timings(stage_h: f32, float_speed: f32, cadence_mult: f32) -> (f64, f64, f64) {
        let speed = (float_speed.clamp(0.4, 2.5) * cadence_mult.clamp(1.0, 1.75)) as f64;
        let h_scale = (stage_h as f64 / 235.0).clamp(0.75, 2.6) / speed;
        let lead_dur = (0.36 / speed.sqrt()).clamp(0.22, 0.46);
        let mid_dur = (1.72 * h_scale).clamp(0.95, 3.10);
        // Keep exit_dur strictly proportional to mid_dur (~0.38x) so C¹ velocity continuity
        // across p = 0.75 ALWAYS accelerates outward (no braking wall at end of middle 1/2!).
        let exit_dur = (mid_dur * 0.38).clamp(0.36, 1.20);
        (lead_dur, mid_dur, exit_dur)
    }

    /// Evaluates the C¹-continuous 3-zone vertical progress `p` (0.0 = bottom edge, 1.0 = top edge),
    /// base opacity, Zone 1 entry ratio `0..1`, and Zone 3 exit ratio `0..1`.
    ///
    /// Velocity is strictly positive and continuous across BOTH boundaries (`p = 0.28` and `p = 0.75`)
    /// and depends only on `rel_t` + stage timings (never per-word duration), making vertical
    /// overtaking or boundary pile-ups mathematically impossible.
    pub fn evaluate_three_zone_motion(
        rel_t: f32,
        is_active: bool,
        orb_energy: f32,
        lead_dur: f32,
        mid_dur: f32,
        exit_dur: f32,
    ) -> Option<(f32, f32, f32, f32)> {
        if rel_t < -lead_dur || rel_t > mid_dur + exit_dur {
            return None;
        }

        let safe_lead = lead_dur.max(0.10);
        let safe_mid = mid_dur.max(0.35);
        let safe_exit = exit_dur.max(0.10);

        // Exact C¹ boundary slopes matching Zone 2 entry and exit velocities
        let v_mid_start = MID_SPAN * 0.86 / safe_mid;
        let v_mid_end = MID_SPAN * (0.86 + 0.28) / safe_mid;

        let (p, opacity, zone1_ratio, zone3_ratio) = if rel_t < 0.0 {
            // Zone 1 (Bottom 1/4): crisp one-by-one launch decelerating smoothly TO v_mid_start
            let a = ((rel_t + safe_lead) / safe_lead).clamp(0.0, 1.0);
            let u_end = (v_mid_start * safe_lead).min(P_ENTER * 0.68);
            let p = u_end * a + (P_ENTER - u_end) * (1.0 - (1.0 - a).powf(2.4));
            let z = (p / P_ENTER).clamp(0.0, 1.0);
            let op = z.powf(1.25) * 0.80;
            (p, op, z, 0.0)
        } else if rel_t <= safe_mid {
            // Zone 2 (Middle 1/2: p = 0.28..0.75): calm, clear, steadily breathing upward drift
            let b = (rel_t / safe_mid).clamp(0.0, 1.0);
            let p = P_ENTER + MID_SPAN * (0.86 * b + 0.14 * b * b);
            let op = if is_active {
                0.82 + 0.18 * orb_energy.clamp(0.0, 1.0)
            } else if orb_energy > 0.01 {
                0.96 - b * 0.10
            } else {
                0.80 + (1.0 - b) * 0.04
            };
            (p, op, 1.0, 0.0)
        } else {
            // Zone 3 (Top 1/4: p = 0.75..1.11): starts at EXACT v_mid_end and accelerates cleanly away
            let c = ((rel_t - safe_mid) / safe_exit).clamp(0.0, 1.0);
            let u_start = (v_mid_end * safe_exit).min(EXIT_SPAN * 0.72);
            let p = P_EXIT + u_start * c + (EXIT_SPAN - u_start) * c.powf(2.4);
            let op = 0.86 * (1.0 - c).powf(1.5);
            (p, op, 1.0, c)
        };

        if opacity <= 0.01 {
            return None;
        }
        Some((p, opacity, zone1_ratio, zone3_ratio))
    }

    /// Target emphasized resting scale reached AFTER the glowing orb enters the word.
    pub fn target_post_hit_scale(emphasis: f32) -> f32 {
        let em_norm = ((emphasis - 0.76) / (1.38 - 0.76)).clamp(0.0, 1.0);
        0.78 + em_norm * 0.70
    }

    /// Restrained compact scale held BEFORE the glowing orb enters the word.
    /// Keeps stressed words poised (`<= 0.88`) so orb impact delivers a dramatic, unmistakable bloom.
    pub fn pre_hit_scale(emphasis: f32) -> f32 {
        if emphasis < 0.92 {
            (0.74 + (emphasis - 0.76).max(0.0) * 0.50).clamp(0.72, 0.82)
        } else {
            (0.82 + (emphasis - 0.92).min(0.46) * 0.13).clamp(0.82, 0.88)
        }
    }

    /// Evaluates `(final_scale, orb_energy, impact_flash)` from orb entry state `hit_age`.
    /// - Before orb enters (`hit_age == None`): stays compact and un-ignited.
    /// - The moment orb enters (`hit_age >= 0.0`): blooms elastically into its emphasized scale
    ///   with a stronger overshoot & radiant flash on stressed/held words!
    pub fn evaluate_orb_emphasis(
        emphasis: f32,
        hit_age: Option<f32>,
        is_active: bool,
        zone1_ratio: f32,
        zone3_ratio: f32,
    ) -> (f32, f32, f32) {
        let pre = Self::pre_hit_scale(emphasis);
        let post = Self::target_post_hit_scale(emphasis);
        let em_norm = ((emphasis - 0.76) / (1.38 - 0.76)).clamp(0.0, 1.0);

        let entry_mult = 0.84 + 0.16 * zone1_ratio.clamp(0.0, 1.0);
        let exit_mult = 1.0 - 0.18 * zone3_ratio.clamp(0.0, 1.0);

        match hit_age {
            None => {
                let sc = (pre * entry_mult * exit_mult).clamp(0.56, 1.64);
                (sc, 0.0, 0.0)
            }
            Some(age) => {
                let t = age.max(0.0);
                // Crisp tactile swell right after orb enters (0.0s -> 0.13s)
                let rise = 1.0 - (1.0 - (t / 0.13).clamp(0.0, 1.0)).powf(3.0);
                // Smooth elastic overshoot peaking around ~0.12s, settling cleanly by 0.34s
                let pop = if t < 0.34 {
                    let u = t / 0.34;
                    (u * std::f32::consts::PI).sin().powf(1.2) * (1.0 - u * 0.35)
                } else {
                    0.0
                };
                let overshoot = 0.05 + em_norm * 0.13;

                // After orb leaves to next word, relax gently by ~7% while preserving size contrast
                let linger_settle = if is_active || t < 0.34 {
                    1.0
                } else {
                    let s = ((t - 0.34) / 0.45).clamp(0.0, 1.0);
                    1.0 - s * 0.07
                };

                let base_bloom = pre + (post - pre) * rise;
                let raw_scale = (base_bloom * linger_settle + overshoot * pop) * exit_mult;

                let impact_flash = if t < 0.28 {
                    let u = t / 0.28;
                    (1.0 - u).powf(1.6) * (0.55 + em_norm * 0.45)
                } else {
                    0.0
                };

                (raw_scale.clamp(0.56, 1.64), rise, impact_flash)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_three_zone_word_pos(
        w: &LyricWordBubble,
        idx: usize,
        rel_t: f32,
        is_active: bool,
        hit_age: Option<f32>,
        lead_dur: f32,
        mid_dur: f32,
        exit_dur: f32,
        dip_w: f32,
        top_bar_h: f32,
        stage_h: f32,
    ) -> Option<ActiveWordPos> {
        let pre_energy = hit_age
            .map(|t| 1.0 - (1.0 - (t.max(0.0) / 0.13).clamp(0.0, 1.0)).powf(3.0))
            .unwrap_or(0.0);

        let (p, opacity, zone1_ratio, zone3_ratio) = Self::evaluate_three_zone_motion(
            rel_t, is_active, pre_energy, lead_dur, mid_dur, exit_dur,
        )?;

        let (final_scale, orb_energy, impact_flash) = Self::evaluate_orb_emphasis(
            w.emphasis,
            hit_age,
            is_active,
            zone1_ratio,
            zone3_ratio,
        );

        let pad_x = (dip_w * 0.13).max(36.0);
        let anchor_x = (dip_w * w.flow_x).clamp(pad_x, (dip_w - pad_x).max(pad_x));

        let bottom_y = top_bar_h + stage_h + 12.0;
        let span_y = stage_h + 16.0;
        let y = bottom_y - p * span_y;

        let outer_factor = if p < P_ENTER {
            (P_ENTER - p) / P_ENTER
        } else if p > P_EXIT {
            (p - P_EXIT) / 0.25
        } else {
            0.0
        };
        let x = (anchor_x + w.seed.fan_dir * outer_factor * 14.0)
            .clamp(pad_x, (dip_w - pad_x).max(pad_x));
        let rot_deg = w.seed.tilt_deg * outer_factor * 0.65;
        let reserve_scale = Self::target_post_hit_scale(w.emphasis);

        Some(ActiveWordPos {
            id: w.id,
            x,
            y,
            opacity,
            scale: final_scale,
            rot_deg,
            is_active,
            emphasis: w.emphasis,
            orb_energy,
            impact_flash,
            word_idx: idx,
            line_index: w.line_index,
            base_x: x,
            base_y: y,
            reserve_scale,
        })
    }

    /// 2D anti-overlap solver (Horizontal-first with wall transfer, then chronological vertical
    /// fallback when a row is horizontally saturated) plus soft spatial edge-opacity fading.
    /// Guarantees zero visual overlapping even during dense rapid speech bursts!
    pub fn resolve_overlaps_2d(
        positions: &mut [ActiveWordPos],
        sizes: &[(f32, f32)],
        dip_w: f32,
        top_bar_h: f32,
        stage_h: f32,
    ) {
        let n = positions.len().min(sizes.len());
        if n == 0 || dip_w <= 20.0 {
            return;
        }

        let edge_pad = 8.0f32;
        let clamp_x = |x: f32, half_w: f32| -> f32 {
            let lo = (half_w + edge_pad).min(dip_w * 0.5);
            let hi = (dip_w - half_w - edge_pad).max(lo);
            x.clamp(lo, hi)
        };

        // Deterministic chronological order: oldest (highest y) first -> newest (lowest y) last
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| (positions[i].word_idx, positions[i].id));

        // 1. Clamp every word strictly inside canvas, reserving width for post-hit bloom
        //    so blooming words expand symmetrically in place without hitting borders!
        for &i in &order {
            let eff_scale = positions[i].scale.max(positions[i].reserve_scale);
            let half_w = sizes[i].0 * eff_scale * 0.5;
            positions[i].x = clamp_x(positions[i].x, half_w);
        }

        // 2. Four passes of horizontal separation with leftover push transfer on wall clamp
        for _ in 0..4 {
            for a in 0..n {
                let i = order[a];
                for &j in &order[(a + 1)..n] {
                    let hh_i = sizes[i].1 * positions[i].scale * 0.5;
                    let hh_j = sizes[j].1 * positions[j].scale * 0.5;
                    if (positions[i].y - positions[j].y).abs() >= hh_i + hh_j + 4.0 {
                        continue;
                    }

                    let hw_i = sizes[i].0 * positions[i].scale * 0.5;
                    let hw_j = sizes[j].0 * positions[j].scale * 0.5;
                    let min_dx = hw_i + hw_j + 10.0;
                    let dx = positions[j].x - positions[i].x;
                    let abs_dx = dx.abs();
                    if abs_dx < min_dx {
                        let push = min_dx - abs_dx;
                        let dir = if abs_dx > 1.5 {
                            dx.signum()
                        } else if (positions[j].base_x - positions[i].base_x).abs() > 1.0 {
                            (positions[j].base_x - positions[i].base_x).signum()
                        } else if (i + j) % 2 == 0 {
                            1.0
                        } else {
                            -1.0
                        };

                        let (wi, wj) = if positions[i].is_active && !positions[j].is_active {
                            (0.0, 1.0)
                        } else if positions[j].is_active && !positions[i].is_active {
                            (1.0, 0.0)
                        } else {
                            (0.5, 0.5)
                        };

                        let old_xi = positions[i].x;
                        let old_xj = positions[j].x;
                        let new_xi = clamp_x(old_xi - dir * push * wi, hw_i);
                        let new_xj = clamp_x(old_xj + dir * push * wj, hw_j);
                        let moved = (old_xi - new_xi).abs() + (new_xj - old_xj).abs();
                        positions[i].x = new_xi;
                        positions[j].x = new_xj;

                        // Transfer remaining push if one word hit a canvas boundary
                        let rem = push - moved;
                        if rem > 0.5 {
                            if !positions[j].is_active {
                                positions[j].x = clamp_x(positions[j].x + dir * rem, hw_j);
                            }
                            let now_dx = (positions[j].x - positions[i].x).abs();
                            if now_dx < min_dx && !positions[i].is_active {
                                let rem2 = min_dx - now_dx;
                                positions[i].x = clamp_x(positions[i].x - dir * rem2, hw_i);
                            }
                        }
                    }
                }
            }
        }

        // 3. Four passes of chronological vertical separation ONLY for pairs that remain
        //    horizontally blocked (saturated dense row). Older words always yield UPWARD
        //    toward exit, newer words yield DOWNWARD to wait their turn — never crossing!
        for _ in 0..4 {
            for a in 0..n {
                let i = order[a]; // chronologically older (higher on screen)
                for &j in &order[(a + 1)..n] {
                    // chronologically newer (lower on screen)
                    let hw_i = sizes[i].0 * positions[i].scale * 0.5;
                    let hw_j = sizes[j].0 * positions[j].scale * 0.5;
                    if (positions[j].x - positions[i].x).abs() >= hw_i + hw_j + 6.0 {
                        continue;
                    }
                    let hh_i = sizes[i].1 * positions[i].scale * 0.5;
                    let hh_j = sizes[j].1 * positions[j].scale * 0.5;
                    let min_dy = hh_i + hh_j + 4.0;
                    let cur_dy = positions[j].y - positions[i].y;
                    if cur_dy < min_dy {
                        let needed = min_dy - cur_dy;
                        if positions[i].is_active && !positions[j].is_active {
                            positions[j].y += needed;
                        } else if positions[j].is_active && !positions[i].is_active {
                            positions[i].y -= needed;
                        } else {
                            positions[i].y -= needed * 0.55;
                            positions[j].y += needed * 0.45;
                        }
                    }
                }
            }
        }

        // 4. Soft spatial opacity envelope near outer top/bottom edges so displaced words
        //    fade cleanly rather than hard-clipping or crowding at the window boundary.
        let top_fade_start = top_bar_h - 4.0;
        let top_fade_end = top_bar_h + (stage_h * 0.14).clamp(14.0, 32.0);
        let bot_fade_end = top_bar_h + stage_h + 10.0;
        let bot_fade_start = top_bar_h + stage_h - (stage_h * 0.09).clamp(10.0, 22.0);

        for pos in positions.iter_mut().take(n) {
            let top_env = if pos.y < top_fade_end {
                ((pos.y - top_fade_start) / (top_fade_end - top_fade_start).max(1.0))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };
            let bot_env = if pos.y > bot_fade_start {
                ((bot_fade_end - pos.y) / (bot_fade_end - bot_fade_start).max(1.0))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };
            pos.opacity *= top_env * bot_env;
        }
    }

    fn estimate_target_cadence(
        list: &[LyricWordBubble],
        is_live_wall_mode: bool,
        ref_time: f64,
    ) -> f32 {
        if list.len() < 3 {
            return 1.0;
        }
        let (first_t, last_t, count) = if is_live_wall_mode {
            let mut count = 0usize;
            let mut min_t = f64::INFINITY;
            let mut max_t = f64::NEG_INFINITY;
            for w in list.iter().rev().take(18) {
                let t = w.spawn_wall_sec.unwrap_or(w.start_time);
                if t >= ref_time - 2.6 && t <= ref_time + 1.4 {
                    count += 1;
                    min_t = min_t.min(t);
                    max_t = max_t.max(t);
                }
            }
            (min_t, max_t, count)
        } else {
            let lo = list.partition_point(|b| b.start_time < ref_time - 1.8);
            let hi = list.partition_point(|b| b.start_time <= ref_time + 1.4);
            if hi <= lo + 1 {
                return 1.0;
            }
            (list[lo].start_time, list[hi - 1].start_time, hi - lo)
        };

        if count < 3 {
            return 1.0;
        }
        let span = (last_t - first_t).max(0.75);
        let words_per_sec = ((count - 1) as f64 / span).clamp(0.5, 8.0);
        // Comfortable baseline ~2.3 words/sec -> smoothly scales up to 1.65x during fast speech/rap
        ((words_per_sec / 2.3) as f32).clamp(1.0, 1.65)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        snap: &RenderSnapshot<'_>,
        text_cache: &mut TextLayoutCache,
        dip_w: f32,
        top_bar_h: f32,
        stage_h: f32,
        fx_scale: f32,
        dt: f32,
    ) -> PreparedKineticFrame {
        let cfg = snap.cfg;
        let font_px =
            ((dip_w * 0.062).min(stage_h * 0.145) * cfg.bubble_scale).clamp(15.0, 42.0) as i32;
        text_cache.ensure_word_font(font_px);

        let list = snap.bubbles;
        let ref_time = if snap.is_live_wall_mode {
            snap.now_sec
        } else {
            snap.effective_time
        };
        let target_cadence = Self::estimate_target_cadence(list, snap.is_live_wall_mode, ref_time);
        self.cadence_mult += (target_cadence - self.cadence_mult) * (dt * 1.6).min(1.0);

        let (lead_dur, mid_dur, exit_dur) =
            Self::kinetic_zone_timings(stage_h, cfg.float_speed, self.cadence_mult);
        let max_visible_words = ((stage_h / 7.5) as usize).clamp(24, 96);

        let mut active_word_idx: Option<usize> = None;
        let mut candidate_indices: Vec<(usize, f64)> = Vec::new();

        if snap.is_live_wall_mode {
            let start = list.len().saturating_sub(max_visible_words.min(40));
            for (idx, w) in list.iter().enumerate().skip(start) {
                let spawn_t = w.spawn_wall_sec.unwrap_or(snap.now_sec);
                let rel_t = snap.now_sec - spawn_t;
                if (0.0..=1.2).contains(&rel_t) {
                    active_word_idx = Some(idx);
                }
                if rel_t >= -lead_dur && rel_t <= mid_dur + exit_dur {
                    candidate_indices.push((idx, rel_t));
                }
            }
        } else if !list.is_empty() {
            let min_time = snap.effective_time - (mid_dur + exit_dur + 0.5);
            let max_time = snap.effective_time + lead_dur + 0.12;
            let start_idx = list.partition_point(|b| b.start_time < min_time);
            let end_idx = list.partition_point(|b| b.start_time <= max_time);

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
                if rel_t >= -lead_dur && rel_t <= mid_dur + exit_dur {
                    candidate_indices.push((idx, rel_t));
                }
            }
        }

        // Advance existing orb-impact bloom timers
        for imp in self.word_impacts.values_mut() {
            if snap.is_playing || imp.hit_age < 0.38 {
                imp.hit_age += dt;
            }
        }

        // Reset rewound words & initialize already-sung words cleanly (e.g. after timeline seek)
        for &(idx, rel_t) in &candidate_indices {
            let w = &list[idx];
            if rel_t < -0.02 {
                self.word_impacts.remove(&w.id);
            } else if rel_t > 0.42 && active_word_idx != Some(idx) {
                self.word_impacts
                    .entry(w.id)
                    .or_insert(WordImpact { hit_age: 1.0 });
            }
        }

        // Track orb flight progression toward active word and trigger emphasis bloom ONLY on arrival!
        let mut just_impacted_active = false;
        let mut active_emphasis = 1.0f32;
        if let Some(ai) = active_word_idx {
            let w = &list[ai];
            active_emphasis = w.emphasis;
            let word_dur = (w.end_time - w.start_time).clamp(0.14, 1.20) as f32;

            if w.id != self.last_active_id {
                // If speech jumped past the previous word before arrival completed, finish its bloom gently
                if self.last_active_id != 0 && !self.impact_triggered_for_active {
                    self.word_impacts
                        .entry(self.last_active_id)
                        .or_insert(WordImpact { hit_age: 0.0 });
                }
                self.slide_from_x = self.orb_x;
                self.slide_from_y = self.orb_y;
                self.slide_progress = 0.0;
                self.impact_triggered_for_active = false;
                self.orb_flight_dur = if cfg.fx_enabled {
                    (word_dur * 0.36).clamp(0.085, 0.185)
                } else {
                    0.02
                };
                self.last_active_id = w.id;
            }

            if snap.is_playing || self.slide_progress < 1.0 {
                self.slide_progress =
                    (self.slide_progress + dt / self.orb_flight_dur.max(0.02)).min(1.0);
            }

            if !self.impact_triggered_for_active && self.slide_progress >= ORB_ENTRY_THRESHOLD {
                self.impact_triggered_for_active = true;
                self.word_impacts
                    .insert(w.id, WordImpact { hit_age: 0.0 });
                just_impacted_active = true;
            }
        }

        // Compute base 3-zone positions with orb-arrival emphasis scales
        let mut visible_positions: Vec<ActiveWordPos> = Vec::with_capacity(candidate_indices.len());
        for &(idx, rel_t) in &candidate_indices {
            let w = &list[idx];
            let is_active = if snap.is_live_wall_mode {
                active_word_idx == Some(idx)
            } else {
                active_word_idx == Some(idx)
                    && snap.effective_time >= w.start_time
                    && snap.effective_time <= w.end_time + 0.12
            };
            let hit_age = self.word_impacts.get(&w.id).map(|imp| imp.hit_age);
            if let Some(mut pos) = Self::compute_three_zone_word_pos(
                w,
                idx,
                rel_t as f32,
                is_active,
                hit_age,
                lead_dur as f32,
                mid_dur as f32,
                exit_dur as f32,
                dip_w,
                top_bar_h,
                stage_h,
            ) {
                // Seed with gently decayed previous anti-overlap offset to prevent 1-frame snaps
                if let Some(prev_off) = self.word_offsets.get(&pos.id) {
                    let decay_x = (-dt * 1.8).exp();
                    let decay_y = (-dt * 4.5).exp();
                    pos.x += prev_off.dx * decay_x;
                    pos.y += prev_off.dy * decay_y;
                }
                visible_positions.push(pos);
            }
        }

        // Measure cached layouts first so 2D overlap-avoidance uses exact rendered glyph dimensions
        let mut word_layouts: Vec<(usize, CachedLayout)> =
            Vec::with_capacity(visible_positions.len());
        let mut sizes: Vec<(f32, f32)> = Vec::with_capacity(visible_positions.len());
        for (vi, pos) in visible_positions.iter().enumerate() {
            let w = &list[pos.word_idx];
            if let Some(cached) =
                text_cache.get_or_create(TextStyleKind::Word, &w.text, 600.0, 120.0)
            {
                sizes.push((cached.width, cached.height));
                word_layouts.push((vi, cached));
            } else {
                sizes.push((40.0, 24.0));
            }
        }

        // Resolve 2D overlaps (horizontal first + chronological vertical fallback + edge fade)
        Self::resolve_overlaps_2d(&mut visible_positions, &sizes, dip_w, top_bar_h, stage_h);

        // Persist resolved offsets and prune stale per-word maps
        let mut live_ids: HashSet<u64> = HashSet::with_capacity(visible_positions.len() + 1);
        for pos in &visible_positions {
            live_ids.insert(pos.id);
            self.word_offsets.insert(
                pos.id,
                SmoothedOffset {
                    dx: pos.x - pos.base_x,
                    dy: pos.y - pos.base_y,
                },
            );
        }
        if self.last_active_id != 0 {
            live_ids.insert(self.last_active_id);
        }
        self.word_impacts.retain(|id, _| live_ids.contains(id));
        self.word_offsets.retain(|id, _| live_ids.contains(id));

        let active_entry = active_word_idx
            .and_then(|ai| visible_positions.iter().find(|p| p.word_idx == ai));
        let active_pos = active_entry.map(|p| (p.id, p.x, p.y));
        let active_impact_flash = active_entry.map(|p| p.impact_flash).unwrap_or(0.0);

        if cfg.fx_enabled {
            if let Some((_aid, ax, ay)) = active_pos {
                let eased = ease_in_out_cubic(self.slide_progress);
                if self.slide_progress < 0.99 {
                    let dx = ax - self.slide_from_x;
                    let dy = ay - self.slide_from_y;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let arc_dip = (std::f32::consts::PI * eased).sin() * (dist * 0.09).min(12.0);
                    self.orb_x = self.slide_from_x + dx * eased;
                    self.orb_y = self.slide_from_y + dy * eased + arc_dip;
                } else {
                    let k = (dt * 20.0).min(1.0);
                    self.orb_x += (ax - self.orb_x) * k;
                    self.orb_y += (ay - self.orb_y) * k;
                }

                // Trigger ripple & sparks right when the orb ENTERS the word!
                if just_impacted_active {
                    self.trigger_launch_fx(ax, ay, fx_scale, active_emphasis);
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
            tp.age <= 0.26
        });
        if self.trail.len() > 18 {
            let excess = self.trail.len() - 18;
            self.trail.drain(0..excess);
        }

        self.ripples.retain_mut(|r| {
            r.radius += (r.max_radius - r.radius) * (dt * 7.5).min(1.0) + dt * 15.0 * fx_scale;
            r.alpha -= dt * 1.85;
            r.alpha > 0.01
        });

        self.sparks.retain_mut(|sp| {
            sp.life += dt;
            sp.vx *= 0.94;
            sp.vy *= 0.94;
            sp.x += sp.vx * dt;
            sp.y += sp.vy * dt;
            sp.life < sp.max_life
        });

        // Draw back-to-front (active / blooming words always render cleanly on top!)
        word_layouts.sort_by(|(va, _), (vb, _)| {
            let a = &visible_positions[*va];
            let b = &visible_positions[*vb];
            let za = if a.is_active {
                10.0 + a.impact_flash
            } else {
                a.scale + a.impact_flash * 2.0
            };
            let zb = if b.is_active {
                10.0 + b.impact_flash
            } else {
                b.scale + b.impact_flash * 2.0
            };
            za.partial_cmp(&zb).unwrap_or(std::cmp::Ordering::Equal)
        });

        PreparedKineticFrame {
            visible_positions,
            word_layouts,
            active_word_idx,
            active_pos,
            active_emphasis,
            active_impact_flash,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw(
        &self,
        ctx: &ID2D1DeviceContext,
        brush: &ID2D1SolidColorBrush,
        round_stroke: &ID2D1StrokeStyle,
        orb_brush: Option<&ID2D1RadialGradientBrush>,
        snap: &RenderSnapshot<'_>,
        prepared: &PreparedKineticFrame,
        master_alpha: f32,
        fx_scale: f32,
    ) {
        let cfg = snap.cfg;
        let palette = cfg.effective_palette();

        // 1. Luminous Aurora FX
        if cfg.fx_enabled {
            ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_ADD);
            let [or, og, ob] = palette.orb_rgb;
            let [cr, cg, cb] = palette.orb_core;

            // Delicate connecting filament between adjacent words on the same line
            if let Some(ai) = prepared.active_word_idx {
                let chain_start = ai.saturating_sub(2);
                for k in chain_start..ai {
                    let pa = prepared.visible_positions.iter().find(|p| p.word_idx == k);
                    let pb = prepared
                        .visible_positions
                        .iter()
                        .find(|p| p.word_idx == k + 1);
                    if let (Some(a), Some(b)) = (pa, pb) {
                        if a.line_index == b.line_index {
                            let alpha = a.opacity.min(b.opacity) * 0.22 * master_alpha;
                            if alpha > 0.01 {
                                brush.SetColor(&rgba(or, og, ob, alpha));
                                ctx.DrawLine(
                                    D2D_POINT_2F { x: a.x, y: a.y },
                                    D2D_POINT_2F { x: b.x, y: b.y },
                                    brush,
                                    1.05 * fx_scale.max(0.7),
                                    round_stroke,
                                );
                            }
                        }
                    }
                }
            }

            // Luminous comet streak trailing behind the flying orb
            if self.trail.len() > 2 {
                for i in 1..self.trail.len() {
                    let p0 = &self.trail[i - 1];
                    let p1 = &self.trail[i];
                    let life_ratio = (1.0 - p1.age / 0.26).max(0.0);
                    let alpha = life_ratio * life_ratio * 0.42 * master_alpha;
                    if alpha > 0.01 {
                        brush.SetColor(&rgba(or, og, ob, alpha));
                        let lw = (life_ratio * 3.4 * fx_scale).max(0.75);
                        ctx.DrawLine(
                            D2D_POINT_2F { x: p0.x, y: p0.y },
                            D2D_POINT_2F { x: p1.x, y: p1.y },
                            brush,
                            lw,
                            round_stroke,
                        );
                    }
                }
            }

            // Arrival shockwave ripples (emitted when orb enters the word)
            for r in &self.ripples {
                let alpha = r.alpha * 0.44 * master_alpha;
                if alpha > 0.01 {
                    brush.SetColor(&rgba(or, og, ob, alpha));
                    ctx.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: r.x, y: r.y },
                            radiusX: r.radius,
                            radiusY: r.radius,
                        },
                        brush,
                        1.15 * fx_scale.max(0.75),
                        None,
                    );
                }
            }

            // Luminous sparks bursting on orb entry
            for sp in &self.sparks {
                let ratio = 1.0 - (sp.life / sp.max_life);
                let alpha = ratio * 0.72 * master_alpha;
                if alpha > 0.01 {
                    brush.SetColor(&rgba(cr, cg, cb, alpha));
                    let rad = sp.size * (0.45 + 0.55 * ratio);
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: sp.x, y: sp.y },
                            radiusX: rad,
                            radiusY: rad,
                        },
                        brush,
                    );
                }
            }

            // Radiant light orb: crisp flying pearl that flares & absorbs into the word on impact!
            if prepared.active_pos.is_some() {
                let pulse = 1.0 + ((snap.now_sec as f32) * 4.2).sin() * 0.05;
                let em_boost =
                    ((prepared.active_emphasis - 0.85) / 0.53).clamp(0.0, 1.0);
                let in_flight = self.slide_progress < ORB_ENTRY_THRESHOLD;
                let base_r = if in_flight { 19.0 } else { 23.0 };
                let flare_r = prepared.active_impact_flash * (14.0 + em_boost * 10.0);
                let halo_r = (base_r + flare_r) * fx_scale * pulse;

                if let Some(rad_brush) = orb_brush {
                    rad_brush.SetCenter(D2D_POINT_2F {
                        x: self.orb_x,
                        y: self.orb_y,
                    });
                    rad_brush.SetRadiusX(halo_r);
                    rad_brush.SetRadiusY(halo_r);
                    let halo_op = (0.78 + prepared.active_impact_flash * 0.22).min(1.0);
                    rad_brush.SetOpacity(master_alpha * halo_op);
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

                // Bright luminous inner pearl clearly visible as the ball swoops INTO the word,
                // then smoothly dissolves into the expanding text's aura once absorbed!
                let core_vis = if self.slide_progress < ORB_ENTRY_THRESHOLD {
                    1.0
                } else {
                    1.0 - ((self.slide_progress - ORB_ENTRY_THRESHOLD) / 0.24).clamp(0.0, 1.0)
                };
                if core_vis > 0.02 {
                    let core_r = (3.8 + core_vis * 1.4) * fx_scale;
                    brush.SetColor(&rgba(cr, cg, cb, core_vis * 0.92 * master_alpha));
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: self.orb_x,
                                y: self.orb_y,
                            },
                            radiusX: core_r,
                            radiusY: core_r,
                        },
                        brush,
                    );
                }
            }
        }

        // 2. Draw Kinetic Words centered accurately on their true DirectWrite glyph bounds
        ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
        let [ar, ag, ab] = palette.accent_rgb;

        for (vi, cached) in &prepared.word_layouts {
            let pos = &prepared.visible_positions[*vi];
            let alpha = (pos.opacity * master_alpha).clamp(0.0, 1.0);
            if alpha <= 0.01 {
                continue;
            }

            let mat = word_transform(
                cached.left + cached.width * 0.5,
                cached.top + cached.height * 0.5,
                pos.scale,
                pos.rot_deg,
                pos.x,
                pos.y,
            );
            ctx.SetTransform(&mat);

            // Crisp 2-pass dark contrast shadow (fast & readable on light and dark wallpapers)
            brush.SetColor(&rgba(0.0, 0.0, 0.0, alpha * 0.86));
            for &(ox, oy) in &[(-1.0, 1.4), (1.1, 1.8)] {
                ctx.DrawTextLayout(
                    D2D_POINT_2F { x: ox, y: oy },
                    &cached.layout,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }

            // Ignite aurora glow & peak luminance AFTER the orb enters the word!
            let ignited = (pos.is_active && pos.orb_energy > 0.05) || pos.impact_flash > 0.05;
            if ignited {
                let em_boost = (pos.emphasis - 0.82).max(0.0);
                let glow_strength = if pos.is_active {
                    (0.38 + em_boost * 0.45) * pos.orb_energy + pos.impact_flash * 0.34
                } else {
                    pos.impact_flash * (0.42 + em_boost * 0.35)
                }
                .min(0.82);

                if glow_strength > 0.02 {
                    brush.SetColor(&rgba(ar, ag, ab, alpha * glow_strength));
                    let spread = 1.4 + pos.impact_flash * 0.8;
                    for &(ox, oy) in &[(-spread, 0.0), (spread, 0.0)] {
                        ctx.DrawTextLayout(
                            D2D_POINT_2F { x: ox, y: oy },
                            &cached.layout,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                }
                let bright = (0.90 + 0.10 * pos.orb_energy.max(pos.impact_flash)).clamp(0.0, 1.0);
                brush.SetColor(&rgba(1.0, 1.0, 1.0, alpha * bright));
            } else {
                let tone = if pos.orb_energy <= 0.01 {
                    // Pre-orb poised waiting tone
                    0.85
                } else if pos.emphasis < 0.88 {
                    0.84
                } else if pos.emphasis > 1.15 {
                    0.98
                } else {
                    0.93
                };
                brush.SetColor(&rgba(0.95, 0.98, 1.0, alpha * tone));
            }

            ctx.DrawTextLayout(
                D2D_POINT_2F { x: 0.0, y: 0.0 },
                &cached.layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_three_zone_kinetic_fast_slow_fast_c1_continuous_no_braking_walls() {
        let (lead_s, mid_s, exit_s) = KineticState::kinetic_zone_timings(235.0, 1.0, 1.0);
        let (lead_t, mid_t, exit_t) = KineticState::kinetic_zone_timings(560.0, 1.0, 1.0);
        let (_, mid_fast, _) = KineticState::kinetic_zone_timings(235.0, 1.0, 1.6);

        assert!(lead_s <= 0.46 && lead_t <= 0.46);
        assert!(mid_t + exit_t > (mid_s + exit_s) * 1.6);
        assert!(mid_fast < mid_s * 0.72, "high speech density should speed up flow");

        let lead = lead_s as f32;
        let mid = mid_s as f32;
        let exit = exit_s as f32;
        let eps = 0.005f32;

        // 1. Zone 1 launch is fast (> 2x Zone 2 speed)
        let (p_b0, op_b0, _, _) =
            KineticState::evaluate_three_zone_motion(-lead + 0.02, false, 0.0, lead, mid, exit)
                .unwrap();
        let (p_b1, _, _, _) =
            KineticState::evaluate_three_zone_motion(-lead + 0.07, false, 0.0, lead, mid, exit)
                .unwrap();
        let v_bottom = (p_b1 - p_b0) / 0.05;
        assert!(p_b0 < P_ENTER && op_b0 < 0.50);

        // 2. C¹ velocity continuity at start of Middle 1/2 (rel_t = 0.0) — NO dead stop!
        let (p_z1_end, _, _, _) =
            KineticState::evaluate_three_zone_motion(-eps, false, 0.0, lead, mid, exit).unwrap();
        let (p_z2_0, _, _, _) =
            KineticState::evaluate_three_zone_motion(0.0, true, 1.0, lead, mid, exit).unwrap();
        let (p_z2_1, _, _, _) =
            KineticState::evaluate_three_zone_motion(eps, true, 1.0, lead, mid, exit).unwrap();
        let v_in = (p_z2_0 - p_z1_end) / eps;
        let v_mid_start = (p_z2_1 - p_z2_0) / eps;
        assert!(
            v_in >= v_mid_start * 0.95 && (v_in - v_mid_start).abs() < 0.05,
            "Zone 1->2 transition must be C¹ continuous (v_in={v_in}, v_mid_start={v_mid_start})"
        );
        assert!(v_bottom > v_mid_start * 2.0);

        // 3. C¹ velocity continuity at end of Middle 1/2 (rel_t = mid) — NO braking wall at p=0.75!
        let (p_z2_pre, _, _, _) =
            KineticState::evaluate_three_zone_motion(mid - eps, false, 1.0, lead, mid, exit)
                .unwrap();
        let (p_z2_end, _, _, _) =
            KineticState::evaluate_three_zone_motion(mid, false, 1.0, lead, mid, exit).unwrap();
        let (p_z3_post, _, _, _) =
            KineticState::evaluate_three_zone_motion(mid + eps, false, 1.0, lead, mid, exit)
                .unwrap();
        let v_mid_end = (p_z2_end - p_z2_pre) / eps;
        let v_exit_start = (p_z3_post - p_z2_end) / eps;
        assert!(
            v_exit_start >= v_mid_end * 0.96,
            "Zone 2->3 must NEVER slow down at p=0.75 (v_mid_end={v_mid_end}, v_exit_start={v_exit_start})"
        );

        // 4. Late Zone 3 accelerates smoothly ("càng mờ càng nhanh")
        let t_late = mid + exit * 0.80;
        let (p_t0, op_t0, _, _) =
            KineticState::evaluate_three_zone_motion(t_late, false, 1.0, lead, mid, exit).unwrap();
        let (p_t1, op_t1, _, _) =
            KineticState::evaluate_three_zone_motion(t_late + 0.05, false, 1.0, lead, mid, exit)
                .unwrap();
        let v_top_late = (p_t1 - p_t0) / 0.05;
        assert!(p_t0 > P_EXIT && op_t1 < op_t0);
        assert!(v_top_late > v_mid_start * 2.0);
    }

    #[test]
    fn test_orb_entry_delayed_emphasis_bloom() {
        // Stressed hero word enters compact BEFORE orb arrives
        let (sc_before, energy_before, flash_before) =
            KineticState::evaluate_orb_emphasis(1.36, None, true, 1.0, 0.0);
        assert!(sc_before <= 0.90, "word must stay compact before orb enters, got {sc_before}");
        assert_eq!(energy_before, 0.0);
        assert_eq!(flash_before, 0.0);

        // The moment orb enters (~0.11s after entry), stressed word blooms dramatically!
        let (sc_peak, energy_peak, flash_peak) =
            KineticState::evaluate_orb_emphasis(1.36, Some(0.11), true, 1.0, 0.0);
        assert!(
            sc_peak >= 1.48,
            "stressed word must bloom big after orb enters, got {sc_peak}"
        );
        assert!(energy_peak > 0.90);
        assert!(flash_peak > 0.30);

        // Passing word stays delicate even after orb passes through
        let (sc_pass_peak, _, _) =
            KineticState::evaluate_orb_emphasis(0.78, Some(0.11), true, 1.0, 0.0);
        assert!(
            sc_pass_peak < 0.92 && sc_peak > sc_pass_peak * 1.55,
            "strong emphasis contrast required (hero={sc_peak}, passing={sc_pass_peak})"
        );
    }

    #[test]
    fn test_kinetic_2d_anti_overlap_saturated_dense_speech_burst() {
        // Simulate 5 wide English words (Jim Rohn speech burst) all arriving near the same Y band
        // on a compact 390x235 window where horizontal separation alone CANNOT fit all 5 on one row!
        let mut pos = vec![
            ActiveWordPos {
                id: 1,
                x: 100.0,
                y: 110.0,
                opacity: 0.9,
                scale: 1.25,
                rot_deg: 0.0,
                is_active: false,
                emphasis: 1.25,
                orb_energy: 1.0,
                impact_flash: 0.0,
                word_idx: 0,
                line_index: 0,
                base_x: 100.0,
                base_y: 110.0,
                reserve_scale: 1.33,
            },
            ActiveWordPos {
                id: 2,
                x: 160.0,
                y: 116.0,
                opacity: 0.9,
                scale: 1.10,
                rot_deg: 0.0,
                is_active: false,
                emphasis: 1.05,
                orb_energy: 1.0,
                impact_flash: 0.0,
                word_idx: 1,
                line_index: 0,
                base_x: 160.0,
                base_y: 116.0,
                reserve_scale: 1.10,
            },
            ActiveWordPos {
                id: 3,
                x: 200.0,
                y: 122.0,
                opacity: 1.0,
                scale: 1.40,
                rot_deg: 0.0,
                is_active: true,
                emphasis: 1.35,
                orb_energy: 1.0,
                impact_flash: 0.5,
                word_idx: 2,
                line_index: 0,
                base_x: 200.0,
                base_y: 122.0,
                reserve_scale: 1.44,
            },
            ActiveWordPos {
                id: 4,
                x: 240.0,
                y: 126.0,
                opacity: 0.85,
                scale: 0.86,
                rot_deg: 0.0,
                is_active: false,
                emphasis: 0.95,
                orb_energy: 0.0,
                impact_flash: 0.0,
                word_idx: 3,
                line_index: 0,
                base_x: 240.0,
                base_y: 126.0,
                reserve_scale: 1.0,
            },
            ActiveWordPos {
                id: 5,
                x: 14.0, // would clip left edge without reserve clamping
                y: 130.0,
                opacity: 0.85,
                scale: 0.86,
                rot_deg: 0.0,
                is_active: false,
                emphasis: 1.25,
                orb_energy: 0.0,
                impact_flash: 0.0,
                word_idx: 4,
                line_index: 0,
                base_x: 14.0,
                base_y: 130.0,
                reserve_scale: 1.33,
            },
        ];
        let sizes = vec![
            (110.0, 26.0),
            (105.0, 26.0),
            (115.0, 26.0),
            (95.0, 26.0),
            (100.0, 26.0),
        ];

        KineticState::resolve_overlaps_2d(&mut pos, &sizes, 390.0, 0.0, 235.0);

        // Active word stayed anchored
        assert!((pos[2].x - 200.0).abs() < 0.5);
        assert!((pos[2].y - 122.0).abs() < 0.5);

        // Left-edge word clamped strictly inside canvas (even reserving bloom width!)
        let hw5 = sizes[4].0 * pos[4].scale * 0.5;
        assert!(pos[4].x >= hw5 + 7.9, "word 5 clipped left edge: x={}", pos[4].x);

        // Verify ZERO 2D bounding-box overlaps across ALL 10 pairs!
        for i in 0..pos.len() {
            for j in (i + 1)..pos.len() {
                let hw_i = sizes[i].0 * pos[i].scale * 0.5;
                let hw_j = sizes[j].0 * pos[j].scale * 0.5;
                let hh_i = sizes[i].1 * pos[i].scale * 0.5;
                let hh_j = sizes[j].1 * pos[j].scale * 0.5;
                let overlap_x = (pos[i].x - pos[j].x).abs() < (hw_i + hw_j);
                let overlap_y = (pos[i].y - pos[j].y).abs() < (hh_i + hh_j);
                assert!(
                    !(overlap_x && overlap_y),
                    "Pair ({i}, {j}) still overlaps! i=({:.1},{:.1}) j=({:.1},{:.1})",
                    pos[i].x,
                    pos[i].y,
                    pos[j].x,
                    pos[j].y
                );
            }
        }
    }
}
