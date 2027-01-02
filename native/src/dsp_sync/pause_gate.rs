//! Mute-safe instrumental pause and drop gate.

use super::*;

const PAUSE_GATE_ENGAGE_SEC: f64 = 2.8;
const PAUSE_GATE_RESUME_SEC: f64 = 0.20;
const PAUSE_GATE_MAX_HOLD_SEC: f64 = 45.0;
const PAUSE_GATE_ANCHOR_MIN_DROP_SEC: f64 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PauseGateEvent {
    HoldAt {
        lyric_sec: f64,
    },
    Release {
        /// Session-only paired anchor `(drop_start_media, drop_end_media, hold_lyric_sec)` emitted
        /// iff the audible non-vocal instrumental break lasted >= 4.0s and ended on vocal return.
        drop_anchor: Option<(f64, f64, f64)>,
    },
}

#[derive(Debug, Clone, Copy)]
struct ActiveHold {
    drop_start_media: f64,
    lyric_sec: f64,
}

pub struct VocalPauseGate {
    prev_media_t: Option<f64>,
    non_vocal_sec: f64,
    vocal_return_sec: f64,
    active_hold: Option<ActiveHold>,
    suppressed_until_vocal: bool,
}

impl VocalPauseGate {
    pub fn new() -> Self {
        Self {
            prev_media_t: None,
            non_vocal_sec: 0.0,
            vocal_return_sec: 0.0,
            active_hold: None,
            suppressed_until_vocal: false,
        }
    }

    pub fn reset(&mut self) {
        self.prev_media_t = None;
        self.non_vocal_sec = 0.0;
        self.vocal_return_sec = 0.0;
        self.active_hold = None;
        self.suppressed_until_vocal = false;
    }

    pub fn reset_returning_release(&mut self) -> Option<PauseGateEvent> {
        let was_holding = self.active_hold.is_some();
        self.reset();
        if was_holding {
            Some(PauseGateEvent::Release { drop_anchor: None })
        } else {
            None
        }
    }

    pub fn active_hold_lyric_sec(&self) -> Option<f64> {
        self.active_hold.map(|h| h.lyric_sec)
    }

    pub fn update(
        &mut self,
        frame: VocalFrame,
        mapped_lyric_t: f64,
        lyric_expects_vocal: bool,
        next_line_start: Option<f64>,
    ) -> Option<PauseGateEvent> {
        if !frame.media_t.is_finite() || !mapped_lyric_t.is_finite() {
            return None;
        }
        let dt = match self.prev_media_t {
            Some(prev) => {
                let d = frame.media_t - prev;
                if (-0.10..0.0).contains(&d) {
                    // Minor clock-sync jitter: keep hold & accumulators intact without jumping backward
                    self.prev_media_t = Some(prev);
                    TEMPLATE_BIN_SEC
                } else if !(0.0..=0.60).contains(&d) {
                    let release = self.reset_returning_release();
                    self.prev_media_t = Some(frame.media_t);
                    return release;
                } else {
                    self.prev_media_t = Some(frame.media_t);
                    d.max(0.005)
                }
            }
            None => {
                self.prev_media_t = Some(frame.media_t);
                TEMPLATE_BIN_SEC
            }
        };

        // Digital silence / mute bypass: never hold or emit an anchor when player is muted!
        if !frame.is_audible_audio {
            self.non_vocal_sec = 0.0;
            self.vocal_return_sec = 0.0;
            self.suppressed_until_vocal = false;
            if self.active_hold.take().is_some() {
                return Some(PauseGateEvent::Release { drop_anchor: None });
            }
            return None;
        }

        if let Some(hold) = self.active_hold {
            if frame.vocal_prob >= 0.48 {
                self.vocal_return_sec += dt;
                if self.vocal_return_sec >= PAUSE_GATE_RESUME_SEC {
                    self.active_hold = None;
                    self.non_vocal_sec = 0.0;
                    self.vocal_return_sec = 0.0;
                    let drop_end = (frame.media_t - PAUSE_GATE_RESUME_SEC).max(hold.drop_start_media);
                    let drop_anchor = if (drop_end - hold.drop_start_media)
                        >= PAUSE_GATE_ANCHOR_MIN_DROP_SEC
                    {
                        Some((hold.drop_start_media, drop_end, hold.lyric_sec))
                    } else {
                        None
                    };
                    return Some(PauseGateEvent::Release { drop_anchor });
                }
            } else {
                self.vocal_return_sec = 0.0;
                if (frame.media_t - hold.drop_start_media) >= PAUSE_GATE_MAX_HOLD_SEC {
                    self.active_hold = None;
                    self.non_vocal_sec = 0.0;
                    self.suppressed_until_vocal = true;
                    return Some(PauseGateEvent::Release { drop_anchor: None });
                }
            }
            return None;
        }

        if self.suppressed_until_vocal {
            if frame.vocal_prob >= 0.48 {
                self.vocal_return_sec += dt;
                if self.vocal_return_sec >= PAUSE_GATE_RESUME_SEC {
                    self.suppressed_until_vocal = false;
                    self.vocal_return_sec = 0.0;
                }
            } else {
                self.vocal_return_sec = 0.0;
            }
            return None;
        }

        if frame.vocal_prob < 0.22 && lyric_expects_vocal {
            self.non_vocal_sec += dt;
            if self.non_vocal_sec >= PAUSE_GATE_ENGAGE_SEC {
                let safe_mapped = mapped_lyric_t.max(0.0);
                let hold_lyric = match next_line_start {
                    Some(ns) if ns > safe_mapped && (ns - safe_mapped) <= 2.5 => {
                        (ns - 0.08).max(safe_mapped)
                    }
                    _ => safe_mapped,
                };
                self.active_hold = Some(ActiveHold {
                    drop_start_media: frame.media_t,
                    lyric_sec: hold_lyric,
                });
                self.vocal_return_sec = 0.0;
                return Some(PauseGateEvent::HoldAt {
                    lyric_sec: hold_lyric,
                });
            }
        } else {
            self.non_vocal_sec = 0.0;
        }

        None
    }
}
