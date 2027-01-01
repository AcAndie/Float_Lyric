//! Live 50 Hz vocal features. The worker owns the rolling baselines and publishes
//! an independent snapshot in one atomic word. No caption timestamps are changed.
use crate::dsp_sync::VocalFrame;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct ProsodySnapshot {
    pub speech_energy: f32,
    pub stress: f32,
    pub pitch_rel: f32,
    pub onset_pulse: f32,
}
// Four Q16 channels, with pitch centered at 32768. Raw zero denotes an idle slot.
pub fn pack_prosody(p: ProsodySnapshot) -> u64 {
    let q = |x: f32| (x.clamp(0., 1.) * 65535.).round() as u64;
    let pitch = (p.pitch_rel.clamp(-1., 1.) * 32767.).round() as i32 + 32768;
    q(p.speech_energy) | (q(p.stress) << 16) | ((pitch as u64) << 32) | (q(p.onset_pulse) << 48)
}
pub fn unpack_prosody(v: u64) -> ProsodySnapshot {
    if v == 0 {
        return Default::default();
    }
    let q = |i: u32| ((v >> i) as u16) as f32 / 65535.;
    ProsodySnapshot {
        speech_energy: q(0),
        stress: q(16),
        pitch_rel: ((((v >> 32) as u16) as f32 - 32768.) / 32767.).max(-1.),
        onset_pulse: q(48),
    }
}
pub fn store_prosody(slot: &AtomicU64, p: ProsodySnapshot) {
    slot.store(pack_prosody(p), Ordering::Relaxed)
}
pub fn load_prosody(slot: &AtomicU64) -> ProsodySnapshot {
    unpack_prosody(slot.load(Ordering::Relaxed))
}

fn median(x: &mut [f32]) -> f32 {
    x.sort_unstable_by(f32::total_cmp);
    (x[x.len() / 2] + x[(x.len() - 1) / 2]) * 0.5
}
struct Ring<const N: usize> {
    buf: [f32; N],
    len: usize,
    next: usize,
    center: f32,
}
impl<const N: usize> Ring<N> {
    fn new() -> Self {
        Self {
            buf: [0.; N],
            len: 0,
            next: 0,
            center: 0.,
        }
    }
    fn push(&mut self, x: f32) {
        self.buf[self.next] = x;
        self.next = (self.next + 1) % N;
        self.len = (self.len + 1).min(N);
        // Sort a stack copy so the circular buffer stays in insertion order.
        let mut scratch = self.buf;
        self.center = median(&mut scratch[..self.len]);
    }
}
fn follow(x: &mut f32, target: f32, release: f32) {
    *x += (target - *x) * if target > *x { 0.45 } else { release };
}
pub struct ProsodyTracker {
    speech: bool,
    out: ProsodySnapshot,
    loud: Ring<300>,
    pitch: Ring<150>,
    floor: f32,
    last: Option<f32>,
    pending: Option<f32>,
    recent: [f32; 3],
    count: usize,
    shift: [f32; 12],
    run: usize,
}
impl ProsodyTracker {
    pub fn new(speech: bool) -> Self {
        Self {
            speech,
            out: Default::default(),
            loud: Ring::new(),
            pitch: Ring::new(),
            floor: 0.012,
            last: None,
            pending: None,
            recent: [0.; 3],
            count: 0,
            shift: [0.; 12],
            run: 0,
        }
    }
    pub fn clear_output(&mut self) {
        self.out = Default::default();
        self.run = 0;
        self.count = 0;
        self.pending = None;
    }
    pub fn reset(&mut self) {
        *self = Self::new(self.speech)
    }
    fn contour(&mut self, hz: f32) {
        let st = 12. * (hz / 100.).log2();
        if self.last.is_some_and(|x| (st - x).abs() > 10.)
            && !self.pending.is_some_and(|x| (st - x).abs() <= 2.5)
        {
            self.pending = Some(st);
            self.run = 0;
            return;
        }
        self.last = Some(st);
        self.pending = None;
        self.recent.rotate_left(1);
        self.recent[2] = st;
        self.count = (self.count + 1).min(3);
        let x = if self.count == 3 {
            let mut scratch = self.recent;
            median(&mut scratch)
        } else {
            st
        };
        let delta = x - self.pitch.center;
        // Sustained notes in music should keep their pitch contour.
        if self.speech && self.pitch.len >= 8 && delta.abs() > 5.5 {
            if self.run > 0 && delta * (self.shift[0] - self.pitch.center) < 0. {
                self.run = 0
            }
            self.shift[self.run] = x;
            self.run += 1;
            if self.run == 12 {
                self.pitch = Ring::new();
                for v in self.shift {
                    self.pitch.push(v)
                }
                self.run = 0;
                self.recent = [x; 3];
                self.out.pitch_rel = 0.;
                return;
            }
        } else {
            self.run = 0
        }
        self.pitch.push(x);
        if self.pitch.len >= 8 {
            self.out.pitch_rel +=
                (((x - self.pitch.center) / 6.).clamp(-1., 1.) - self.out.pitch_rel) * 0.22
        }
    }
    pub fn update(&mut self, f: VocalFrame) -> ProsodySnapshot {
        let p = &mut self.out;
        if !f.is_audible_audio {
            self.run = 0;
            self.pending = None;
            self.count = 0;
            for x in [
                &mut p.speech_energy,
                &mut p.stress,
                &mut p.pitch_rel,
                &mut p.onset_pulse,
            ] {
                *x *= 0.65;
                if x.abs() < 0.005 {
                    *x = 0.
                }
            }
            return *p;
        }
        let prob = f.raw_vocal_prob.max(f.vocal_prob).clamp(0., 1.);
        let db = 20. * (f.vocal_rms + 1e-6).log10();
        let level = if self.loud.len >= 4 {
            ((db - self.loud.center + 14.) / 20.).clamp(0., 1.)
        } else {
            f.vocal_energy
        };
        follow(
            &mut p.speech_energy,
            if f.raw_vocal_prob < 0.22 {
                level * 0.25
            } else {
                prob * (0.3 + 0.7 * level)
            },
            0.24,
        );
        let mut onset = 0.;
        if f.vocal_rms > 0.0015 && (prob >= 0.2 || f.onset_flux > self.floor * 1.5) {
            let diff = f.onset_flux - self.floor;
            self.floor = (self.floor + diff * if diff > 0. { 0.04 } else { 0.08 }).max(0.008);
            onset = ((f.onset_flux / self.floor - 1.35) / 2.4).clamp(0., 1.) * (prob / 0.2).min(1.);
        }
        p.onset_pulse = onset.max(p.onset_pulse * 0.78);
        let mut stress = 0.;
        if prob >= 0.28 && f.vocal_rms > 0.001 {
            self.loud.push(db);
            let n = self.loud.len;
            if n >= 4 {
                let mut deviations = self.loud.buf.map(|x| (x - self.loud.center).abs());
                let spread = (1.4826 * median(&mut deviations[..n])).clamp(2.5, 5.);
                let z = ((db - self.loud.center) / (2.4 * spread)).clamp(0., 1.)
                    * (n as f32 / 12.).min(1.);
                stress = (0.68 * z + 0.32 * onset) * ((prob - 0.18) / 0.45).clamp(0., 1.);
            }
        }
        follow(&mut p.stress, stress, 0.18);
        if let Some(hz) = f
            .f0_hz
            .filter(|h| prob >= 0.32 && (85.0..=900.).contains(h))
        {
            self.contour(hz)
        } else {
            self.run = 0;
            self.pending = None;
            p.pitch_rel *= 0.9
        }
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn voice(hz: f32, db: f32) -> VocalFrame {
        VocalFrame {
            is_audible_audio: true,
            raw_vocal_prob: 1.,
            vocal_rms: 10f32.powf(db / 20.),
            f0_hz: Some(hz),
            ..Default::default()
        }
    }
    #[test]
    fn transport() {
        let a = AtomicU64::new(0);
        assert_eq!(load_prosody(&a), ProsodySnapshot::default());
        for x in [-1., -0.65, 0., 1.] {
            store_prosody(
                &a,
                ProsodySnapshot {
                    pitch_rel: x,
                    stress: 0.42,
                    speech_energy: f32::NAN,
                    onset_pulse: f32::INFINITY,
                },
            );
            let p = load_prosody(&a);
            assert!(
                (p.pitch_rel - x).abs() < 1e-4
                    && (p.stress - 0.42).abs() < 1e-4
                    && p.speech_energy == 0.
                    && p.onset_pulse == 1.
            );
        }
    }
    #[test]
    fn silence_and_transients() {
        let mut t = ProsodyTracker::new(true);
        for _ in 0..40 {
            t.update(voice(180., -20.));
        }
        t.out = ProsodySnapshot {
            speech_energy: 1.,
            stress: 1.,
            pitch_rel: -1.,
            onset_pulse: 1.,
        };
        for _ in 0..10 {
            t.update(Default::default());
        }
        let p = t.out;
        assert!(
            [p.speech_energy, p.stress, p.pitch_rel.abs(), p.onset_pulse]
                .iter()
                .all(|x| *x < 0.02)
        );
        assert_eq!(t.loud.len, 40);
        assert!(
            t.update(VocalFrame {
                onset_flux: 1.,
                raw_vocal_prob: 0.,
                f0_hz: None,
                ..voice(180., -15.)
            })
            .onset_pulse
                < 0.02
        );
    }
    #[test]
    fn pitch_shift() {
        for speech in [true, false] {
            let mut t = ProsodyTracker::new(speech);
            for _ in 0..40 {
                t.update(voice(115., -20.));
            }
            for h in [230., 85., 115.] {
                assert!(t.update(voice(h, -20.)).pitch_rel.abs() < 0.08)
            }
            for _ in 0..15 {
                t.update(voice(230., -20.));
            }
            if speech {
                assert!(t.out.pitch_rel.abs() < 0.2)
            } else {
                assert!(t.out.pitch_rel > 0.8)
            }
        }
    }
    #[test]
    fn short_bimodal_baseline() {
        let mut t = ProsodyTracker::new(true);
        for i in 0..80 {
            t.update(voice(150., [-24., -18.][i % 2]));
        }
        for _ in 0..35 {
            t.update(voice(150., -12.));
        }
        // The rolling median is now -18 dB, MAD is 6 dB and spread is capped at 5.
        assert!((t.out.stress - 0.34).abs() < 0.01);
    }
    #[test]
    fn sustained_stress() {
        let mut t = ProsodyTracker::new(true);
        for i in 0..225 {
            t.update(voice(150., [-24., -21., -18.][i % 3]));
        }
        for _ in 0..75 {
            t.update(voice(150., -12.));
        }
        assert!(t.out.stress > 0.55);
    }
    #[test]
    fn pcm_gain() {
        let mut peaks = vec![];
        for amp in [0.04, 0.30] {
            let mut fe = crate::dsp_sync::VocalFrontEnd::new_with_mode(48000, true);
            let mut frames = vec![];
            let mut t = ProsodyTracker::new(true);
            let pcm: Vec<_> = (0..98400)
                .flat_map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / 48000.;
                    let v = amp
                        * (0.8 + 0.2 * (4. * a).cos())
                        * ((180. * a).sin() + 0.6 * (540. * a).sin() + 0.35 * (1260. * a).sin())
                        * if i >= 86400 { 2. } else { 1. };
                    [v, v]
                })
                .collect();
            fe.push_stereo_interleaved(&pcm, 2.05, &mut frames);
            let (mut stress, mut onset, mut base) = (0f32, 0f32, 0f32);
            for f in frames {
                let p = t.update(f);
                if f.media_t > 1.8 {
                    stress = stress.max(p.stress);
                    onset = onset.max(p.onset_pulse)
                } else {
                    base += p.stress
                }
            }
            assert!(
                stress > 0.5 && onset > 0.3 && base / 90. < 0.25,
                "{amp} {stress} {onset} {base}"
            );
            peaks.push(stress)
        }
        assert!((peaks[1] - peaks[0]).abs() < 0.18)
    }
}
