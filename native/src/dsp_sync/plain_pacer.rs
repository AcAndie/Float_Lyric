//! Vocal-gated pacing for lyrics without timestamps.

use super::*;

const PLAIN_INTRO_VOCAL_SEC: f64 = 0.35;
const PLAIN_BREAK_ENGAGE_SEC: f64 = 2.5;
const PLAIN_BREAK_RESUME_SEC: f64 = 0.20;
const PLAIN_MAX_HOLD_SEC: f64 = 45.0;

pub struct PlainVocalPacer {
    total_lyric_span: f64,
    track_duration: f64,
    pace_rate: f64,
    pos: f64,
    waiting_for_intro: bool,
    intro_wait_sec: f64,
    intro_vocal_sec: f64,
    frozen_in_break: bool,
    break_non_vocal_sec: f64,
    break_hold_sec: f64,
    break_resume_sec: f64,
    suppressed_break_until_vocal: bool,
}

impl PlainVocalPacer {
    pub fn new(total_lyric_span: f64, track_duration: f64) -> Self {
        let span = if total_lyric_span.is_finite() {
            total_lyric_span.max(5.0)
        } else {
            120.0
        };
        let dur = if track_duration.is_finite() {
            track_duration.max(10.0)
        } else {
            span
        };
        let pace_rate = (span / (dur * 0.80).max(10.0)).clamp(0.65, 1.35);
        Self {
            total_lyric_span: span,
            track_duration: dur,
            pace_rate,
            pos: 0.0,
            waiting_for_intro: true,
            intro_wait_sec: 0.0,
            intro_vocal_sec: 0.0,
            frozen_in_break: false,
            break_non_vocal_sec: 0.0,
            break_hold_sec: 0.0,
            break_resume_sec: 0.0,
            suppressed_break_until_vocal: false,
        }
    }

    #[cfg(test)]
    pub fn current_pos(&self) -> f64 {
        self.pos
    }

    pub fn reset_for_seek(&mut self, new_media_t: f64) {
        let safe_t = if new_media_t.is_finite() {
            new_media_t.max(0.0)
        } else {
            0.0
        };
        let ratio = (safe_t / self.track_duration).clamp(0.0, 1.0);
        self.pos = ratio * self.total_lyric_span;
        self.waiting_for_intro = safe_t <= 1.0;
        self.intro_wait_sec = 0.0;
        self.intro_vocal_sec = 0.0;
        self.frozen_in_break = false;
        self.break_non_vocal_sec = 0.0;
        self.break_hold_sec = 0.0;
        self.break_resume_sec = 0.0;
        self.suppressed_break_until_vocal = false;
    }

    pub fn update(&mut self, frame: VocalFrame, dt_sec: f64) -> f64 {
        let dt = if dt_sec.is_finite() {
            dt_sec.clamp(0.0, 0.25)
        } else {
            0.0
        };
        if dt <= 0.0 {
            return self.pos;
        }

        // Mute bypass: never stall intro or mid-song pacing during digital silence
        if !frame.is_audible_audio {
            self.waiting_for_intro = false;
            self.frozen_in_break = false;
            self.break_non_vocal_sec = 0.0;
            self.break_hold_sec = 0.0;
            self.break_resume_sec = 0.0;
            self.suppressed_break_until_vocal = false;
            self.pos = (self.pos + dt * self.pace_rate).min(self.total_lyric_span);
            return self.pos;
        }

        if self.waiting_for_intro {
            if frame.vocal_prob >= 0.50 {
                self.intro_vocal_sec += dt;
                if self.intro_vocal_sec >= PLAIN_INTRO_VOCAL_SEC {
                    self.waiting_for_intro = false;
                    self.pos = (self.pos + dt * self.pace_rate).min(self.total_lyric_span);
                }
            } else {
                self.intro_vocal_sec = 0.0;
                self.intro_wait_sec += dt;
                if self.intro_wait_sec >= PLAIN_MAX_HOLD_SEC {
                    self.waiting_for_intro = false;
                }
            }
            return self.pos;
        }

        if self.frozen_in_break {
            if frame.vocal_prob >= 0.48 {
                self.break_resume_sec += dt;
                if self.break_resume_sec >= PLAIN_BREAK_RESUME_SEC {
                    self.frozen_in_break = false;
                    self.break_non_vocal_sec = 0.0;
                    self.break_hold_sec = 0.0;
                    self.break_resume_sec = 0.0;
                    self.pos = (self.pos + dt * self.pace_rate).min(self.total_lyric_span);
                }
            } else {
                self.break_resume_sec = 0.0;
                self.break_hold_sec += dt;
                if self.break_hold_sec >= PLAIN_MAX_HOLD_SEC {
                    self.frozen_in_break = false;
                    self.break_non_vocal_sec = 0.0;
                    self.break_hold_sec = 0.0;
                    self.suppressed_break_until_vocal = true;
                }
            }
            return self.pos;
        }

        self.pos = (self.pos + dt * self.pace_rate).min(self.total_lyric_span);

        if self.suppressed_break_until_vocal {
            if frame.vocal_prob >= 0.48 {
                self.break_resume_sec += dt;
                if self.break_resume_sec >= PLAIN_BREAK_RESUME_SEC {
                    self.suppressed_break_until_vocal = false;
                    self.break_resume_sec = 0.0;
                }
            } else {
                self.break_resume_sec = 0.0;
            }
            return self.pos;
        }

        if frame.vocal_prob < 0.22 {
            self.break_non_vocal_sec += dt;
            if self.break_non_vocal_sec >= PLAIN_BREAK_ENGAGE_SEC {
                self.frozen_in_break = true;
                self.break_hold_sec = 0.0;
                self.break_resume_sec = 0.0;
            }
        } else {
            self.break_non_vocal_sec = 0.0;
        }

        self.pos
    }
}
