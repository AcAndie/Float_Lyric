use super::*;
use std::f32::consts::TAU;

fn gen_centered_vocal_with_side_music(sr: u32, dur_sec: f32, f0: f32) -> Vec<f32> {
    let n = (sr as f32 * dur_sec) as usize;
    let mut out = Vec::with_capacity(n * 2);
    let mut rng: u32 = 0x1234_5678;
    for i in 0..n {
        let t = i as f32 / sr as f32;
        // 4 Hz syllable modulation + harmonic vocal stack (F0..5*F0)
        let syll = 0.55 + 0.45 * (TAU * 4.0 * t).sin();
        let vib = 1.0 + 0.012 * (TAU * 5.5 * t).sin();
        let ph = TAU * f0 * vib * t;
        let vocal = syll
            * (0.42 * ph.sin()
                + 0.30 * (2.0 * ph).sin()
                + 0.22 * (3.0 * ph).sin()
                + 0.14 * (4.0 * ph).sin()
                + 0.08 * (5.0 * ph).sin())
            * 0.32;
        // -12 dB stereo side accompaniment
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = ((rng >> 9) as f32 / (1u32 << 23) as f32) * 2.0 - 1.0;
        let side = noise * 0.05;
        out.push((vocal + side).clamp(-1.0, 1.0));
        out.push((vocal - side).clamp(-1.0, 1.0));
    }
    out
}

fn gen_stereo_drums_and_subbass(sr: u32, dur_sec: f32) -> Vec<f32> {
    let n = (sr as f32 * dur_sec) as usize;
    let mut out = Vec::with_capacity(n * 2);
    let mut rng: u32 = 0x9E37_79B9;
    for i in 0..n {
        let t = i as f32 / sr as f32;
        // Sub-bass kick (70 Hz)
        let sub = 0.35 * (TAU * 70.0 * t).sin();
        // Wide side-panned broadband snare/percussion
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = ((rng >> 9) as f32 / (1u32 << 23) as f32) * 2.0 - 1.0;
        let hit = if (t * 2.0).fract() < 0.12 { 0.35 } else { 0.14 };
        let side = noise * hit;
        out.push((sub + side).clamp(-1.0, 1.0));
        out.push((sub - side).clamp(-1.0, 1.0));
    }
    out
}

fn gen_mono_vocal(sr: u32, dur_sec: f32, f0: f32) -> Vec<f32> {
    let n = (sr as f32 * dur_sec) as usize;
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        let t = i as f32 / sr as f32;
        let syll = 0.55 + 0.45 * (TAU * 4.2 * t).sin();
        let ph = TAU * f0 * t;
        let v = syll
            * (0.45 * ph.sin()
                + 0.30 * (2.0 * ph).sin()
                + 0.20 * (3.0 * ph).sin()
                + 0.12 * (4.0 * ph).sin())
            * 0.35;
        out.push(v);
        out.push(v);
    }
    out
}

mod frontend_and_aligner;
mod learner_and_cache;
mod pacing_e2e;
mod pause_and_pacer;
