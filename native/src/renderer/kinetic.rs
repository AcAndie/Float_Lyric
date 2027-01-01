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

const P_ENTER: f32 = 0.25;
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
    latched_stress: f32,
    latched_pitch: f32,
    /// Elapsed seconds since the glowing orb entered this word
    hit_age: f32,
}

#[derive(Clone, Copy)]
struct WordMotion {
    /// Strictly monotonic normalized vertical progress (`0.0 = bottom edge`, `1.11 = exited top`)
    p: f32,
    /// Smoothed horizontal anti-overlap offset from `base_x`
    dx: f32,
}

pub struct ActiveWordPos {
    pitch_y_offset: f32,
    glow_boost: f32,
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
    /// Post-hit target scale reserved for edge clamping so blooming words expand cleanly in place
    pub reserve_scale: f32,
}

pub struct PreparedKineticFrame {
    pub visible_positions: Vec<ActiveWordPos>,
    pub word_layouts: Vec<(usize, CachedLayout)>,
    pub active_word_idx: Option<usize>,
    pub has_active_word: bool,
    pub active_emphasis: f32,
    pub active_impact_flash: f32,
}

pub struct KineticState {
    pause_flow_mult: f32,
    orb_x: f32,
    orb_y: f32,
    last_active_id: u64,
    slide_from_x: f32,
    slide_from_y: f32,
    slide_progress: f32,
    orb_flight_dur: f32,
    impact_triggered_for_active: bool,
    /// Gently adapted speech/rap density multiplier (`1.0` slow song .. `1.32` fast continuous speech)
    cadence_mult: f32,
    /// Previous media reference timestamp for monotonic velocity integration & seek detection
    last_ref_time: Option<f64>,
    word_impacts: HashMap<u64, WordImpact>,
    word_motions: HashMap<u64, WordMotion>,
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

fn pause_flow(p: super::ProsodySnapshot, active: bool) -> f32 {
    if active {
        0.78 + 0.22 * (p.speech_energy / 0.18).min(1.)
    } else {
        1.
    }
}
fn apply_word_prosody(
    pos: &mut ActiveWordPos,
    impact: Option<&WordImpact>,
    live: super::ProsodySnapshot,
    dur: f32,
    frac: f32,
) {
    let salience = 0.55 + 0.45 * ((pos.emphasis - 0.76) / 0.24).clamp(0., 1.);
    let stress = impact.map_or(0., |w| w.latched_stress) * salience;
    pos.pitch_y_offset = -impact.map_or(0., |w| w.latched_pitch) * (0.45 + 0.55 * stress) * 1.4;
    let mut mult = 1. + 0.14 * stress * pos.orb_energy.clamp(0., 1.);
    if pos.is_active {
        mult *= 1. + 0.03 * live.speech_energy + 0.02 * live.onset_pulse;
        pos.glow_boost =
            (stress * 0.14 + live.onset_pulse * 0.06 + super::hold_glow(live, dur, frac) * 0.1)
                .min(0.22)
    } else {
        pos.glow_boost = stress * 0.06
    }
    pos.scale = (pos.scale * mult).min(1.56);
    pos.reserve_scale = pos
        .scale
        .max(pos.reserve_scale * (1. + 0.14 * stress))
        .min(1.56);
}

impl KineticState {
    pub fn new(init_x: f32, init_y: f32) -> Self {
        Self {
            pause_flow_mult: 1.,
            orb_x: init_x,
            orb_y: init_y,
            last_active_id: 0,
            slide_from_x: init_x,
            slide_from_y: init_y,
            slide_progress: 1.0,
            orb_flight_dur: 0.12,
            impact_triggered_for_active: true,
            cadence_mult: 1.0,
            last_ref_time: None,
            word_impacts: HashMap::with_capacity(48),
            word_motions: HashMap::with_capacity(48),
            trail: Vec::with_capacity(28),
            sparks: Vec::with_capacity(28),
            ripples: Vec::with_capacity(12),
            rng_state: 0x9E37_79B9,
        }
    }

    pub fn reset_prosody(&mut self) {
        self.pause_flow_mult = 1.;
        for w in self.word_impacts.values_mut() {
            w.latched_stress = 0.;
            w.latched_pitch = 0.;
        }
    }
    pub fn clear(&mut self) {
        self.pause_flow_mult = 1.;
        self.last_active_id = 0;
        self.slide_progress = 1.0;
        self.impact_triggered_for_active = true;
        self.cadence_mult = 1.0;
        self.last_ref_time = None;
        self.word_impacts.clear();
        self.word_motions.clear();
        self.trail.clear();
        self.sparks.clear();
        self.ripples.clear();
    }

    pub fn clamp_orb_to_bounds(&mut self, dip_w: f32, dip_h: f32) {
        self.orb_x = self.orb_x.clamp(8.0, (dip_w - 8.0).max(8.0));
        self.orb_y = self.orb_y.clamp(8.0, (dip_h - 8.0).max(8.0));
        self.slide_from_x = self.orb_x;
        self.slide_from_y = self.orb_y;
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

    /// Computes phase durations `(lead_dur, mid_dur, exit_dur)` for the silky 3-zone choreography.
    /// `cadence_mult` (`1.0..=1.35`) gently adjusts overall flow speed while per-word velocity
    /// integration guarantees airborne words NEVER stall or slide backward when cadence changes!
    pub fn kinetic_zone_timings(stage_h: f32, float_speed: f32, cadence_mult: f32) -> (f64, f64, f64) {
        let speed = (float_speed.clamp(0.4, 2.5) * cadence_mult.clamp(1.0, 1.38)) as f64;
        // Sub-linear height scaling keeps tall windows (e.g. 600-800px) lively and silky
        let h_scale = (stage_h as f64 / 240.0).powf(0.62).clamp(0.78, 2.05) / speed;
        let mid_dur = (1.68 * h_scale).clamp(0.95, 2.85);
        // Zone 1 enters at ~1.95x cruise speed (avg ~1.48x) -> silky entrance, ZERO sudden braking wall!
        let lead_dur = (mid_dur * (P_ENTER as f64 / (MID_SPAN as f64 * 1.48))).clamp(0.28, 0.92);
        // Zone 3 exits smoothly accelerating from 1.12x -> 2.40x cruise speed
        let exit_dur = (mid_dur * (EXIT_SPAN as f64 / (MID_SPAN as f64 * 1.55))).clamp(0.40, 1.35);
        (lead_dur, mid_dur, exit_dur)
    }

    /// Smooth $C^1$ strictly-positive velocity multiplier along vertical progress `p`:
    /// - Zone 1 (`0.00..0.25`): smoothstep glide from `1.95x` down to `1.00x` (crisp yet silky!)
    /// - Zone 2 (`0.25..0.75`): calm, crystal-clear cruise (`1.00x..1.12x`)
    /// - Zone 3 (`0.75..1.11`): graceful exit acceleration (`1.12x..2.40x`) as text fades out
    #[inline]
    pub fn zone_velocity_mult(p: f32) -> f32 {
        if p < P_ENTER {
            let u = (p / P_ENTER).clamp(0.0, 1.0);
            let smooth = u * u * (3.0 - 2.0 * u);
            1.95 - 0.95 * smooth
        } else if p <= P_EXIT {
            let b = ((p - P_ENTER) / MID_SPAN).clamp(0.0, 1.0);
            1.00 + 0.12 * b
        } else {
            let c = ((p - P_EXIT) / EXIT_SPAN).clamp(0.0, 1.0);
            1.12 + 1.28 * c * c
        }
    }

    /// Evaluates visual opacity and zone ratios directly from monotonic progress `p`.
    #[inline]
    fn evaluate_visuals_from_p(
        p: f32,
        is_active: bool,
        orb_energy: f32,
    ) -> Option<(f32, f32, f32)> {
        if p < -0.02 || p >= P_EXIT + EXIT_SPAN {
            return None;
        }
        let (opacity, zone1_ratio, zone3_ratio) = if p < P_ENTER {
            let z = (p / P_ENTER).clamp(0.0, 1.0);
            let op = z.powf(1.15) * 0.84;
            (op, z, 0.0)
        } else if p <= P_EXIT {
            let b = ((p - P_ENTER) / MID_SPAN).clamp(0.0, 1.0);
            let op = if is_active {
                0.84 + 0.16 * orb_energy.clamp(0.0, 1.0)
            } else if orb_energy > 0.01 {
                0.96 - b * 0.09
            } else {
                0.82 + (1.0 - b) * 0.04
            };
            (op, 1.0, 0.0)
        } else {
            let c = ((p - P_EXIT) / EXIT_SPAN).clamp(0.0, 1.0);
            let op = 0.87 * (1.0 - c).powf(1.45);
            (op, 1.0, c)
        };
        if opacity <= 0.01 {
            return None;
        }
        Some((opacity, zone1_ratio, zone3_ratio))
    }

    /// Closed-form baseline position `p` for seeding newly spawned words or post-seek recovery.
    /// Velocity matches `zone_velocity_mult(p)` smoothly across both zone boundaries.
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

        let safe_lead = lead_dur.max(0.12);
        let safe_mid = mid_dur.max(0.40);
        let safe_exit = exit_dur.max(0.15);

        let v_mid_start = MID_SPAN * 0.94 / safe_mid;
        let v_mid_end = MID_SPAN * 1.06 / safe_mid;

        let p = if rel_t < 0.0 {
            let a = ((rel_t + safe_lead) / safe_lead).clamp(0.0, 1.0);
            let u_end = (v_mid_start * safe_lead).min(P_ENTER * 0.78);
            u_end * a + (P_ENTER - u_end) * (1.0 - (1.0 - a).powf(1.85))
        } else if rel_t <= safe_mid {
            let b = (rel_t / safe_mid).clamp(0.0, 1.0);
            P_ENTER + MID_SPAN * (0.94 * b + 0.06 * b * b)
        } else {
            let c = ((rel_t - safe_mid) / safe_exit).clamp(0.0, 1.0);
            let u_start = (v_mid_end * safe_exit).min(EXIT_SPAN * 0.72);
            P_EXIT + u_start * c + (EXIT_SPAN - u_start) * c.powf(2.0)
        };

        let (opacity, zone1_ratio, zone3_ratio) =
            Self::evaluate_visuals_from_p(p, is_active, orb_energy)?;
        Some((p, opacity, zone1_ratio, zone3_ratio))
    }

    /// Elliptical "rugby-ball" horizontal envelope `E(p)`:
    /// - Bottom (`p = 0.00`): tight cluster (`0.22`) emerging near bottom-center
    /// - Entry  (`p = 0.25`): curved outward blossom (`~0.80`) before the orb arrives
    /// - Middle (`p = 0.54`): widest belly (`1.00`) for spacious, readable dispersion
    /// - Exit   (`p = 0.75`): gently curving back inward (`~0.86`)
    /// - Top    (`p = 1.11`): softly gathered (`0.38`) as words fade away
    #[inline]
    pub fn rugby_envelope(p: f32) -> f32 {
        let u = (p / (P_EXIT + EXIT_SPAN)).clamp(0.0, 1.0);
        let arch = (u * std::f32::consts::PI).sin().max(0.0).powf(0.78);
        let floor = 0.22 + 0.16 * u;
        floor + (1.0 - floor) * arch
    }

    /// Evaluates curved `(x, rot_deg)` along the rugby-ball bouquet for a word with `flow_x` at height `p`.
    #[inline]
    pub fn evaluate_rugby_curve_x(
        flow_x: f32,
        fan_dir: f32,
        tilt_deg: f32,
        p: f32,
        dip_w: f32,
    ) -> (f32, f32) {
        let pad_x = (dip_w * 0.10).max(28.0);
        let center_x = dip_w * 0.5;
        let max_half_spread = (dip_w * 0.38).max(32.0);

        // Map `flow_x` into a volumetric lane `[-1, 1]` with gentle organic sway for center words
        let raw_lane = ((flow_x - 0.5) / 0.32).clamp(-1.0, 1.0);
        let shaped_lane = if raw_lane.abs() < 0.08 {
            fan_dir * 0.55
        } else {
            raw_lane.signum() * raw_lane.abs().powf(0.82)
        };

        let env = Self::rugby_envelope(p);
        let x = (center_x + shaped_lane * max_half_spread * env)
            .clamp(pad_x, (dip_w - pad_x).max(pad_x));

        // Delicate tangent tilt echoes the outward blossom (bottom) and gentle inward gather (top),
        // settling near 0° across the middle reading belly so text remains effortlessly readable.
        let curve_tilt = if p < P_ENTER {
            let z = 1.0 - (p / P_ENTER).clamp(0.0, 1.0);
            shaped_lane * 5.2 * z
        } else if p > P_EXIT {
            let c = ((p - P_EXIT) / EXIT_SPAN).clamp(0.0, 1.0);
            -shaped_lane * 3.6 * c
        } else {
            let b = ((p - P_ENTER) / MID_SPAN).clamp(0.0, 1.0);
            shaped_lane * (1.0 - 2.0 * b) * 1.1
        };
        let rot_deg = (curve_tilt + tilt_deg * 0.25).clamp(-6.5, 6.5);
        (x, rot_deg)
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

        // Words emerge compact in the bottom cluster (`0.72 -> 1.00`), blooming open as they fan out
        let entry_mult = 0.72 + 0.28 * zone1_ratio.clamp(0.0, 1.0);
        let exit_mult = 1.0 - 0.20 * zone3_ratio.clamp(0.0, 1.0);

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
    fn build_word_pos_from_p(
        w: &LyricWordBubble,
        idx: usize,
        p: f32,
        is_active: bool,
        hit_age: Option<f32>,
        dip_w: f32,
        top_bar_h: f32,
        stage_h: f32,
    ) -> Option<ActiveWordPos> {
        let pre_energy = hit_age
            .map(|t| 1.0 - (1.0 - (t.max(0.0) / 0.13).clamp(0.0, 1.0)).powf(3.0))
            .unwrap_or(0.0);

        let (opacity, zone1_ratio, zone3_ratio) =
            Self::evaluate_visuals_from_p(p, is_active, pre_energy)?;

        let (final_scale, orb_energy, impact_flash) = Self::evaluate_orb_emphasis(
            w.emphasis,
            hit_age,
            is_active,
            zone1_ratio,
            zone3_ratio,
        );

        let bottom_y = top_bar_h + stage_h + 12.0;
        let span_y = stage_h + 16.0;
        let y = bottom_y - p * span_y;

        let (x, rot_deg) =
            Self::evaluate_rugby_curve_x(w.flow_x, w.seed.fan_dir, w.seed.tilt_deg, p, dip_w);
        let reserve_scale = Self::target_post_hit_scale(w.emphasis);

        Some(ActiveWordPos {
            pitch_y_offset: 0.,
            glow_boost: 0.,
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
        let max_word_w = (dip_w - edge_pad * 2.0).max(24.0);
        let clamp_x = |x: f32, half_w: f32| -> f32 {
            let lo = (half_w + edge_pad).min(dip_w * 0.5);
            let hi = (dip_w - half_w - edge_pad).max(lo);
            x.clamp(lo, hi)
        };
        let rotated_half_extents = |w: f32, h: f32, scale: f32, rot_deg: f32| -> (f32, f32) {
            let rad = rot_deg.to_radians().abs();
            let (s, c) = rad.sin_cos();
            let hw = (w * c + h * s) * scale * 0.5;
            let hh = (w * s + h * c) * scale * 0.5;
            (hw, hh)
        };

        // Deterministic chronological order: oldest (highest y) first -> newest (lowest y) last
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| (positions[i].word_idx, positions[i].id));

        // 1. Fit oversized single words inside canvas width and clamp every word inside borders,
        //    reserving width for post-hit bloom so blooming words expand cleanly without clipping!
        for &i in &order {
            if sizes[i].0 > 1.0 {
                let fit_max_scale = max_word_w
                    / (2.
                        * rotated_half_extents(sizes[i].0, sizes[i].1, 1., positions[i].rot_deg).0);
                if positions[i].scale > fit_max_scale {
                    positions[i].scale = fit_max_scale;
                }
                if positions[i].reserve_scale > fit_max_scale {
                    positions[i].reserve_scale = fit_max_scale;
                }
            }
            let eff_scale = positions[i].scale.max(positions[i].reserve_scale);
            let (half_w, _) =
                rotated_half_extents(sizes[i].0, sizes[i].1, eff_scale, positions[i].rot_deg);
            positions[i].x = clamp_x(positions[i].x, half_w);
        }

        // 2. Four passes of horizontal separation with leftover push transfer on wall clamp
        for _ in 0..4 {
            for a in 0..n {
                let i = order[a];
                for &j in &order[(a + 1)..n] {
                    let (_, hh_i) = rotated_half_extents(
                        sizes[i].0,
                        sizes[i].1,
                        positions[i].scale,
                        positions[i].rot_deg,
                    );
                    let (_, hh_j) = rotated_half_extents(
                        sizes[j].0,
                        sizes[j].1,
                        positions[j].scale,
                        positions[j].rot_deg,
                    );
                    if (positions[i].y - positions[j].y).abs() >= hh_i + hh_j + 4.0 {
                        continue;
                    }

                    let (hw_i, _) = rotated_half_extents(
                        sizes[i].0,
                        sizes[i].1,
                        positions[i].scale.max(positions[i].reserve_scale),
                        positions[i].rot_deg,
                    );
                    let (hw_j, _) = rotated_half_extents(
                        sizes[j].0,
                        sizes[j].1,
                        positions[j].scale.max(positions[j].reserve_scale),
                        positions[j].rot_deg,
                    );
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

        // 3. Upward-only chronological vertical separation ONLY for pairs that remain
        //    horizontally blocked (saturated dense row). A single reverse pass from newest
        //    to oldest settles all pairs globally because `x` is fixed and `y[i]` only moves up.
        for a in (0..n).rev() {
            let i = order[a]; // chronologically older (higher on screen)
            for &j in &order[(a + 1)..n] {
                // chronologically newer (lower on screen)
                let (hw_i, hh_i) = rotated_half_extents(
                    sizes[i].0,
                    sizes[i].1,
                    positions[i].scale,
                    positions[i].rot_deg,
                );
                let (hw_j, hh_j) = rotated_half_extents(
                    sizes[j].0,
                    sizes[j].1,
                    positions[j].scale,
                    positions[j].rot_deg,
                );
                if (positions[j].x - positions[i].x).abs() >= hw_i + hw_j + 6.0 {
                    continue;
                }
                let min_dy = hh_i + hh_j + 4.0;
                let cur_dy = positions[j].y - positions[i].y;
                if cur_dy < min_dy {
                    let needed = min_dy - cur_dy;
                    positions[i].y -= needed;
                }
            }
        }

        // 4. Soft spatial opacity envelope using glyph top/bottom edges (`pos.y ± hh`) so displaced
        //    words fade cleanly before touching the window boundary or bilingual strip.
        let top_fade_start = top_bar_h - 4.0;
        let top_fade_end = top_bar_h + (stage_h * 0.14).clamp(14.0, 32.0);
        let bot_fade_end = top_bar_h + stage_h + 10.0;
        let bot_fade_start = top_bar_h + stage_h - (stage_h * 0.09).clamp(10.0, 22.0);

        for (idx, pos) in positions.iter_mut().enumerate().take(n) {
            let (_, hh) = rotated_half_extents(sizes[idx].0, sizes[idx].1, pos.scale, pos.rot_deg);
            let top_edge = pos.y - hh;
            let bot_edge = pos.y + hh;
            let top_env = if top_edge < top_fade_end {
                ((top_edge - top_fade_start) / (top_fade_end - top_fade_start).max(1.0))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };
            let bot_env = if bot_edge > bot_fade_start {
                ((bot_fade_end - bot_edge) / (bot_fade_end - bot_fade_start).max(1.0))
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
        // Gentle density modulation (`1.0..=1.32`) integrated via velocity so transitions are silk-smooth
        (1.0 + ((words_per_sec - 2.4).max(0.0) * 0.085) as f32).clamp(1.0, 1.32)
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

        // Detect seeks/jumps vs normal playback flow for strictly monotonic velocity integration
        let (dt_flow, timeline_jumped) = match self.last_ref_time {
            None => (0.0f32, true),
            Some(prev) => {
                let raw_d = ref_time - prev;
                if !raw_d.is_finite() || raw_d < -0.15 || raw_d > 0.75 {
                    (0.0, true)
                } else if snap.is_playing {
                    // Use actual media-clock delta (automatically tracks playbackRate 0.75x..2.0x!)
                    // with a tiny floor tied to `dt` if media clock jittered 0 on a sub-frame
                    let d = (raw_d as f32).clamp(0.0, 0.065);
                    (d, false)
                } else {
                    (0.0, false)
                }
            }
        };
        self.last_ref_time = Some(ref_time);
        if timeline_jumped || !snap.prosody_active {
            self.pause_flow_mult = 1.;
        } else {
            self.pause_flow_mult +=
                (pause_flow(snap.prosody, true) - self.pause_flow_mult) * (1. - (-dt * 10.).exp())
        }
        let dt_flow = dt_flow * self.pause_flow_mult;
        if timeline_jumped {
            self.word_motions.clear();
            self.word_impacts.clear();
            self.trail.clear();
            self.ripples.clear();
            self.sparks.clear();
            self.last_active_id = 0;
            self.slide_progress = 1.0;
            self.impact_triggered_for_active = true;
        }

        let target_cadence = Self::estimate_target_cadence(list, snap.is_live_wall_mode, ref_time);
        // Slow, silky cadence smoothing (~1.8s time constant) + velocity integration = ZERO braking/reversing!
        self.cadence_mult += (target_cadence - self.cadence_mult) * (dt * 0.55).min(1.0);

        let (lead_dur, mid_dur, exit_dur) =
            Self::kinetic_zone_timings(stage_h, cfg.float_speed, self.cadence_mult);
        let base_mid_speed = MID_SPAN / (mid_dur as f32).max(0.45);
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
                let tracked = self.word_motions.contains_key(&w.id);
                if rel_t >= -lead_dur && (tracked || rel_t <= mid_dur + exit_dur + 1.2) {
                    candidate_indices.push((idx, rel_t));
                }
            }
        } else if !list.is_empty() {
            let min_time = snap.effective_time - (mid_dur + exit_dur + 2.0);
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
                let tracked = self.word_motions.contains_key(&w.id);
                if rel_t >= -lead_dur && (tracked || rel_t <= mid_dur + exit_dur) {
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
                self.word_impacts.entry(w.id).or_insert(WordImpact {
                    latched_stress: 0.,
                    latched_pitch: 0.,
                    hit_age: 1.0,
                });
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
                if self.last_active_id != 0 && !self.impact_triggered_for_active {
                    self.word_impacts
                        .entry(self.last_active_id)
                        .or_insert(WordImpact {
                            latched_stress: 0.,
                            latched_pitch: 0.,
                            hit_age: 0.0,
                        });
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
                self.word_impacts.insert(
                    w.id,
                    WordImpact {
                        latched_stress: 0.,
                        latched_pitch: 0.,
                        hit_age: 0.0,
                    },
                );
                just_impacted_active = true;
            }
            if !snap.is_live_wall_mode
                && snap.prosody_active
                && snap.effective_time - w.start_time <= 0.42
            {
                if let Some(imp) = self
                    .word_impacts
                    .get_mut(&w.id)
                    .filter(|i| i.hit_age < 0.22)
                {
                    imp.latched_stress = imp.latched_stress.max(snap.prosody.stress);
                    imp.latched_pitch += (snap.prosody.pitch_rel - imp.latched_pitch)
                        * if just_impacted_active {
                            1.
                        } else {
                            (dt * 12.).min(1.)
                        };
                }
            }
        } else if self.slide_progress < 1.0 {
            // Settle in-flight orb progress even when paused/stopped/instrumental so
            // `has_active_particles()` finishes cleanly and VSyncPacer returns to 0% CPU.
            self.slide_progress =
                (self.slide_progress + dt / self.orb_flight_dur.max(0.02)).min(1.0);
        }

        // Integrate per-word vertical progress `p` strictly forward (`p += v(p) * dt_flow > 0`)!
        let bottom_y = top_bar_h + stage_h + 12.0;
        let span_y = (stage_h + 16.0).max(1.0);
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

            let (p_now, prev_dx) = if let Some(motion) = self.word_motions.get_mut(&w.id) {
                let v = base_mid_speed * Self::zone_velocity_mult(motion.p);
                motion.p += v * dt_flow;
                (motion.p, motion.dx)
            } else if let Some((seed_p, _, _, _)) = Self::evaluate_three_zone_motion(
                rel_t as f32,
                is_active,
                0.0,
                lead_dur as f32,
                mid_dur as f32,
                exit_dur as f32,
            ) {
                self.word_motions.insert(
                    w.id,
                    WordMotion {
                        p: seed_p,
                        dx: 0.0,
                    },
                );
                (seed_p, 0.0)
            } else {
                continue;
            };

            if let Some(mut pos) = Self::build_word_pos_from_p(
                w, idx, p_now, is_active, hit_age, dip_w, top_bar_h, stage_h,
            ) {
                // Start from gently decayed previous X offset for smooth relaxation when neighbors clear
                let seeded_dx = prev_dx * (-dt * 2.2).exp();
                pos.x += seeded_dx;
                if !snap.is_live_wall_mode && snap.prosody_active {
                    let dur = (w.end_time - w.start_time) as f32;
                    apply_word_prosody(
                        &mut pos,
                        self.word_impacts.get(&w.id),
                        snap.prosody,
                        dur,
                        (snap.effective_time - w.start_time) as f32 / dur.max(0.08),
                    );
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

        // Resolve 2D overlaps LAST (horizontal first + upward-only vertical fallback) so no post-lerp
        // pulls separated words back on top of each other!
        Self::resolve_overlaps_2d(&mut visible_positions, &sizes, dip_w, top_bar_h, stage_h);

        // Persist strictly monotonic upward `p` and resolved horizontal offset `dx` back into `word_motions`
        let mut live_ids: HashSet<u64> = HashSet::with_capacity(visible_positions.len() + 1);
        for pos in visible_positions.iter_mut() {
            live_ids.insert(pos.id);
            let resolved_dx = pos.x - pos.base_x;
            let resolved_p = (bottom_y - pos.y) / span_y;
            if let Some(m) = self.word_motions.get_mut(&pos.id) {
                // Upward-only monotonic clamp: NEVER let any word slip downward!
                m.p = m.p.max(resolved_p);
                m.dx = resolved_dx;
                pos.y = bottom_y - m.p * span_y;
            }
        }
        if self.last_active_id != 0 {
            live_ids.insert(self.last_active_id);
        }
        self.word_impacts.retain(|id, _| live_ids.contains(id));
        self.word_motions.retain(|id, _| live_ids.contains(id));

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
                    let bow = (std::f32::consts::PI * eased).sin();
                    // Graceful curved flight echoing the rugby-ball outer arc as the orb swoops to the word
                    let outward_sign = if (ax - dip_w * 0.5).abs() > 8.0 {
                        (ax - dip_w * 0.5).signum()
                    } else {
                        dx.signum()
                    };
                    let arc_x = outward_sign * bow * (dist * 0.11).min(16.0);
                    let arc_y = bow * (dist * 0.10).min(14.0);
                    self.orb_x = self.slide_from_x + dx * eased + arc_x;
                    self.orb_y = self.slide_from_y + dy * eased + arc_y;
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
                let should_push = self
                    .trail
                    .last()
                    .is_none_or(|last| last.age >= 0.012);
                if should_push {
                    self.trail.push(TrailPoint {
                        x: self.orb_x,
                        y: self.orb_y,
                        age: 0.0,
                    });
                }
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
        if self.trail.len() > 24 {
            let excess = self.trail.len() - 24;
            self.trail.drain(0..excess);
        }

        self.ripples.retain_mut(|r| {
            r.radius += (r.max_radius - r.radius) * (dt * 7.5).min(1.0) + dt * 15.0 * fx_scale;
            r.alpha -= dt * 1.85;
            r.alpha > 0.01
        });

        let spark_drag = 0.94_f32.powf(dt * 60.0);
        self.sparks.retain_mut(|sp| {
            sp.life += dt;
            sp.vx *= spark_drag;
            sp.vy *= spark_drag;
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
            has_active_word: active_pos.is_some(),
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
            if prepared.has_active_word {
                let pulse = 1.0 + ((snap.now_sec as f32) * 4.2).sin() * 0.05;
                let em_boost =
                    ((prepared.active_emphasis - 0.85) / 0.53).clamp(0.0, 1.0);
                let in_flight = self.slide_progress < ORB_ENTRY_THRESHOLD;
                let base_r = if in_flight { 19.0 } else { 23.0 };
                let flare_r = prepared.active_impact_flash * (14.0 + em_boost * 10.0);
                let raw_halo_r = (base_r + flare_r) * fx_scale * pulse;
                let p = if cfg.fx_enabled {
                    snap.prosody
                } else {
                    Default::default()
                };
                let halo_r = raw_halo_r * (1. + 0.14 * p.speech_energy + 0.12 * p.onset_pulse);
                let voice_e = p.speech_energy;

                if let Some(rad_brush) = orb_brush {
                    rad_brush.SetCenter(D2D_POINT_2F {
                        x: self.orb_x,
                        y: self.orb_y,
                    });
                    rad_brush.SetRadiusX(halo_r);
                    rad_brush.SetRadiusY(halo_r);
                    let halo_op = (0.78
                        + prepared.active_impact_flash * 0.22
                        + voice_e * 0.10
                        + p.stress * 0.08)
                        .min(1.0);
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

            let draw_scale = pos.scale;
            let mat = word_transform(
                cached.left + cached.width * 0.5,
                cached.top + cached.height * 0.5,
                draw_scale,
                pos.rot_deg,
                pos.x,
                pos.y + pos.pitch_y_offset,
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

                let glow_strength = (glow_strength + pos.glow_boost).min(0.85);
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
        let (lead_s, mid_s, exit_s) = KineticState::kinetic_zone_timings(240.0, 1.0, 1.0);
        let (lead_t, mid_t, exit_t) = KineticState::kinetic_zone_timings(800.0, 1.0, 1.0);
        let (_, mid_fast, _) = KineticState::kinetic_zone_timings(240.0, 1.0, 1.32);

        assert!(lead_s > 0.25 && lead_t > 0.45);
        assert!(mid_t + exit_t > (mid_s + exit_s) * 1.4);
        assert!(mid_fast < mid_s * 0.85, "high speech density should gently speed up flow");

        // Verify silky, strictly-positive velocity field: ~1.95x enter -> 1.00..1.12x cruise -> ~2.40x exit
        // (NO brutal 12x braking wall!)
        let v_enter = KineticState::zone_velocity_mult(0.0);
        let v_z2_start = KineticState::zone_velocity_mult(P_ENTER);
        let v_z2_end = KineticState::zone_velocity_mult(P_EXIT);
        let v_exit_late = KineticState::zone_velocity_mult(P_EXIT + EXIT_SPAN * 0.95);
        assert!((v_enter - 1.95).abs() < 0.02);
        assert!((v_z2_start - 1.00).abs() < 0.02);
        assert!(v_z2_end > v_z2_start);
        assert!(v_exit_late > 2.20);
        assert!(
            v_enter / v_z2_start <= 2.1,
            "Zone 1->2 deceleration ratio must stay silky (<= 2.1x), got {:.2}x",
            v_enter / v_z2_start
        );

        // Verify velocity integration across fast-to-slow cadence shift on tall 800px window
        // NEVER stalls (v == 0) or moves backward (p_next < p_prev)!
        let mut p = 0.05f32;
        let mut cadence = 1.32f32;
        let dt = 1.0f32 / 60.0;
        for step in 0..240 {
            // Sudden drop from fast sentence (1.32) to slow sentence (1.00) at frame 40!
            let target = if step < 40 { 1.32 } else { 1.00 };
            cadence += (target - cadence) * (dt * 0.55).min(1.0);
            let (_, mid, _) = KineticState::kinetic_zone_timings(800.0, 1.0, cadence);
            let base_speed = MID_SPAN / (mid as f32);
            let dp = base_speed * KineticState::zone_velocity_mult(p) * dt;
            assert!(
                dp > 0.001,
                "Word stalled or reversed during fast->slow transition at frame {step}: dp={dp}"
            );
            p += dp;
            if p >= P_EXIT + EXIT_SPAN {
                break;
            }
        }
        assert!(p >= P_EXIT, "Word must glide smoothly all the way to exit");
    }

    #[test]
    fn test_rugby_ball_curved_trajectory_pinch_belly_gather() {
        let dip_w = 360.0f32;
        let center = dip_w * 0.5;

        // Right-side word (`flow_x = 0.80`) traces a rugby-ball arc:
        // tight cluster at bottom -> widest bloom at middle belly -> softly gathered at top!
        let (x_bot, rot_bot) = KineticState::evaluate_rugby_curve_x(0.80, 0.0, 0.0, 0.0, dip_w);
        let (x_ent, _) = KineticState::evaluate_rugby_curve_x(0.80, 0.0, 0.0, P_ENTER, dip_w);
        let (x_mid, rot_mid) = KineticState::evaluate_rugby_curve_x(0.80, 0.0, 0.0, 0.55, dip_w);
        let (x_top, rot_top) = KineticState::evaluate_rugby_curve_x(0.80, 0.0, 0.0, 1.08, dip_w);

        let d_bot = (x_bot - center).abs();
        let d_ent = (x_ent - center).abs();
        let d_mid = (x_mid - center).abs();
        let d_top = (x_top - center).abs();

        assert!(d_bot < 40.0, "Bottom should emerge tightly clustered, got offset {d_bot}");
        assert!(d_ent > d_bot * 2.5, "Word must bloom outward before orb arrives: {d_bot} -> {d_ent}");
        assert!(d_mid > d_ent && d_mid > 110.0, "Middle belly should be widest, got {d_mid}");
        assert!(
            d_top < d_mid * 0.55 && d_top > d_bot,
            "Top should gather gently inward (wider than bottom pinch, narrower than belly): bot={d_bot}, mid={d_mid}, top={d_top}"
        );
        // Subtle tangent tilt: outward at bottom (+), flat at belly (~0), inward at top (-)
        assert!(rot_bot > 2.5 && rot_mid.abs() < 1.5 && rot_top < -1.5);

        // Left-side word (`flow_x = 0.20`) mirrors symmetrically on the left
        let (xl_mid, _) = KineticState::evaluate_rugby_curve_x(0.20, 0.0, 0.0, 0.55, dip_w);
        assert!(xl_mid < center - 110.0);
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
                pitch_y_offset: 0.,
                glow_boost: 0.,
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
                reserve_scale: 1.33,
            },
            ActiveWordPos {
                pitch_y_offset: 0.,
                glow_boost: 0.,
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
                reserve_scale: 1.10,
            },
            ActiveWordPos {
                pitch_y_offset: 0.,
                glow_boost: 0.,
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
                reserve_scale: 1.44,
            },
            ActiveWordPos {
                pitch_y_offset: 0.,
                glow_boost: 0.,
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
                reserve_scale: 1.0,
            },
            ActiveWordPos {
                pitch_y_offset: 0.,
                glow_boost: 0.,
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
                reserve_scale: 1.33,
            },
        ];
        let orig_ys: Vec<f32> = pos.iter().map(|p| p.y).collect();
        let sizes = vec![
            (110.0, 26.0),
            (105.0, 26.0),
            (115.0, 26.0),
            (95.0, 26.0),
            (100.0, 26.0),
        ];

        KineticState::resolve_overlaps_2d(&mut pos, &sizes, 390.0, 0.0, 235.0);

        // Upward-only vertical separation guarantees NO word is ever pushed downward (`y <= orig_y`)!
        for (p, &oy) in pos.iter().zip(&orig_ys) {
            assert!(
                p.y <= oy + 0.01,
                "Word {} was pushed downward from {:.1} to {:.1}!",
                p.id,
                oy,
                p.y
            );
        }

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

    #[test]
    fn test_kinetic_paused_without_active_word_settles_particles() {
        use windows::Win32::Graphics::DirectWrite::{
            DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED,
        };
        let dwrite: IDWriteFactory = unsafe {
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("DWriteCreateFactory")
        };
        let mut cache = TextLayoutCache::new(dwrite).expect("TextLayoutCache::new");
        let cfg = crate::config::AppConfig::default();
        let mut ks = KineticState::new(195.0, 117.5);
        // Simulate pausing mid-flight with no active word (e.g., stopped or instrumental gap)
        ks.last_active_id = 42;
        ks.slide_progress = 0.25;
        ks.orb_flight_dur = 0.12;
        ks.impact_triggered_for_active = false;

        let snap = RenderSnapshot {
            bubbles: &[],
            lines: &[],
            is_live_wall_mode: false,
            track_title: "",
            track_artist: "",
            source_badge: "",
            status_hint: "",
            toast_text: "",
            effective_time: 10.0,
            now_sec: 10.0,
            dt: 0.016,
            is_playing: false,
            paused_fade_alpha: 1.0,
            paused_fade_target: 1.0,
            hover_dim_alpha: 1.0,
            hover_dim_target: 1.0,
            prosody: Default::default(),
            prosody_active: false,
            cfg: &cfg,
        };
        for _ in 0..40 {
            let _ = ks.prepare(&snap, &mut cache, 390.0, 0.0, 235.0, 1.0, 0.016);
        }
        assert!(
            !ks.has_active_particles(),
            "KineticState spun forever while paused with no active word (slide_progress={})",
            ks.slide_progress
        );
    }

    #[test]
    fn test_kinetic_prepare_zero_overlap_after_smoothing_and_seek_clears_fx() {
        use windows::Win32::Graphics::DirectWrite::{
            DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED,
        };
        let dwrite: IDWriteFactory = unsafe {
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("DWriteCreateFactory")
        };
        let mut cache = TextLayoutCache::new(dwrite).expect("TextLayoutCache::new");
        let cfg = crate::config::AppConfig::default();
        let mut ks = KineticState::new(195.0, 117.5);

        // Two wide words at identical timestamps and identical flow_x (guaranteed horizontal collision!)
        let bubbles = vec![
            LyricWordBubble {
                id: 1,
                text: "Midnight".to_string(),
                start_time: 10.0,
                end_time: 11.0,
                spawn_wall_sec: None,
                line_index: 0,
                flow_x: 0.50,
                seed: crate::lrc::LaunchSeed {
                    fan_dir: 0.0,
                    tilt_deg: 0.0,
                },
                emphasis: 1.0,
            },
            LyricWordBubble {
                id: 2,
                text: "Starlight".to_string(),
                start_time: 10.0,
                end_time: 11.0,
                spawn_wall_sec: None,
                line_index: 0,
                flow_x: 0.50,
                seed: crate::lrc::LaunchSeed {
                    fan_dir: 0.0,
                    tilt_deg: 0.0,
                },
                emphasis: 1.0,
            },
        ];

        let snap = RenderSnapshot {
            bubbles: &bubbles,
            lines: &[],
            is_live_wall_mode: false,
            track_title: "",
            track_artist: "",
            source_badge: "",
            status_hint: "",
            toast_text: "",
            effective_time: 10.2,
            now_sec: 10.2,
            dt: 0.016,
            is_playing: true,
            paused_fade_alpha: 1.0,
            paused_fade_target: 1.0,
            hover_dim_alpha: 1.0,
            hover_dim_target: 1.0,
            prosody: Default::default(),
            prosody_active: false,
            cfg: &cfg,
        };

        let prep = ks.prepare(&snap, &mut cache, 390.0, 0.0, 235.0, 1.0, 0.016);
        assert_eq!(prep.visible_positions.len(), 2);
        let p0 = &prep.visible_positions[0];
        let p1 = &prep.visible_positions[1];
        let (_, l0) = &prep.word_layouts[0];
        let (_, l1) = &prep.word_layouts[1];
        let overlap_x = (p0.x - p1.x).abs() < (l0.width * p0.scale + l1.width * p1.scale) * 0.5;
        let overlap_y = (p0.y - p1.y).abs() < (l0.height * p0.scale + l1.height * p1.scale) * 0.5;
        assert!(
            !(overlap_x && overlap_y),
            "Post-solver x_lerp undid 2D separation! p0=({:.1},{:.1}) p1=({:.1},{:.1})",
            p0.x,
            p0.y,
            p1.x,
            p1.y
        );

        // Seeking +25s MUST clear stale FX particles & trail
        ks.trail.push(TrailPoint { x: 10.0, y: 10.0, age: 0.0 });
        ks.ripples.push(BurstRipple { x: 10.0, y: 10.0, radius: 5.0, max_radius: 20.0, alpha: 0.5 });
        let snap_seek = RenderSnapshot {
            effective_time: 35.0,
            now_sec: 35.0,
            ..snap
        };
        let _ = ks.prepare(&snap_seek, &mut cache, 390.0, 0.0, 235.0, 1.0, 0.016);
        assert!(ks.trail.is_empty(), "Timeline seek left stale orb trail!");
        assert!(ks.ripples.is_empty(), "Timeline seek left stale ripples!");
    }

    #[test]
    fn prosody_bounds() {
        let p = super::super::ProsodySnapshot {
            speech_energy: 1.,
            stress: 1.,
            pitch_rel: 1.,
            onset_pulse: 1.,
        };
        assert_eq!(pause_flow(Default::default(), true), 0.78);
        assert_eq!(pause_flow(p, true), 1.);
        let mut words: Vec<_> = (0..6)
            .map(|i| {
                let mut w = ActiveWordPos {
                    id: i,
                    x: 170.,
                    y: 100.,
                    opacity: 1.,
                    scale: 1.,
                    rot_deg: 12.,
                    is_active: i == 0,
                    emphasis: 1.,
                    orb_energy: 1.,
                    impact_flash: 0.,
                    word_idx: i as usize,
                    line_index: 0,
                    base_x: 170.,
                    reserve_scale: 1.,
                    pitch_y_offset: 0.,
                    glow_boost: 0.,
                };
                apply_word_prosody(
                    &mut w,
                    Some(&WordImpact {
                        latched_stress: 1.,
                        latched_pitch: if i % 2 == 0 { 1. } else { -1. },
                        hit_age: 0.,
                    }),
                    p,
                    1.2,
                    0.6,
                );
                w
            })
            .collect();
        let mut passing = ActiveWordPos { ..words[1] };
        passing.emphasis = 0.76;
        passing.scale = 1.;
        apply_word_prosody(
            &mut passing,
            Some(&WordImpact {
                hit_age: 0.,
                latched_stress: 1.,
                latched_pitch: 0.,
            }),
            p,
            0.2,
            0.,
        );
        assert!((passing.scale - 1.077).abs() < 1e-5 && (words[1].scale - 1.14).abs() < 1e-5);
        let mut sizes = [(90., 30.); 6];
        sizes[0] = (950., 45.);
        KineticState::resolve_overlaps_2d(&mut words, &sizes, 340., 0., 210.);
        let (s, c) = 12f32.to_radians().sin_cos();
        let bounds: Vec<_> = words
            .iter()
            .zip(sizes)
            .map(|(w, (a, b))| {
                (
                    w.x,
                    w.y + w.pitch_y_offset,
                    (a * c + b * s) * w.scale * 0.5,
                    (a * s + b * c) * w.scale * 0.5,
                )
            })
            .collect();
        for (i, &(x, y, w, h)) in bounds.iter().enumerate() {
            assert!(x - w >= 7.999 && x + w <= 332.001);
            for &(u, v, r, t) in &bounds[..i] {
                assert!((x - u).abs() >= w + r || (y - v).abs() >= h + t);
            }
        }
    }
}
