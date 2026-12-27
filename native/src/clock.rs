use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// High-precision media playback clock with `playbackRate` support and drift smoothing.
/// Bridges low-frequency SMTC / browser heartbeats into smooth per-frame lyric timestamps.
pub struct MediaClock {
    base_pos: f64,
    anchor: Instant,
    pub is_playing: bool,
    pub duration: f64,
    playback_rate: f64,
}

impl MediaClock {
    pub fn new() -> Self {
        Self {
            base_pos: 0.0,
            anchor: Instant::now(),
            is_playing: false,
            duration: 0.0,
            playback_rate: 1.0,
        }
    }

    pub fn sanitize_rate(rate: f64) -> f64 {
        if rate.is_finite() && rate > 0.05 {
            rate.clamp(0.25, 4.0)
        } else {
            1.0
        }
    }

    pub fn current_time(&self) -> f64 {
        if !self.is_playing {
            return self.base_pos;
        }
        let elapsed = self.anchor.elapsed().as_secs_f64() * self.playback_rate;
        let t = self.base_pos + elapsed;
        if self.duration > 5.0 {
            t.min(self.duration)
        } else {
            t
        }
    }

    pub fn sync_position(&mut self, pos: f64, last_updated_unix_ms: Option<i64>, force_snap: bool) {
        if !pos.is_finite() || pos < 0.0 {
            return;
        }
        let mut target = pos;
        if self.is_playing {
            if let Some(updated_ms) = last_updated_unix_ms {
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(updated_ms);
                let lag = (now_ms - updated_ms) as f64 / 1000.0;
                // Bound lag by track duration scaled by rate so >3min songs never jump back to 0:00
                let max_lag = if self.duration > 5.0 {
                    (self.duration / self.playback_rate.max(0.25)) + 10.0
                } else {
                    1800.0
                };
                if lag > 0.0 && lag < max_lag {
                    target += lag * self.playback_rate;
                }
            }
        }
        if self.duration > 5.0 {
            target = target.min(self.duration);
        }

        let cur = self.current_time();
        let drift = (target - cur).abs();
        if force_snap || !self.is_playing || drift > 0.45 {
            self.base_pos = target;
            self.anchor = Instant::now();
        } else if drift > 0.09 {
            self.base_pos = cur + (target - cur) * 0.35;
            self.anchor = Instant::now();
        }
    }

    pub fn set_playing(&mut self, playing: bool) {
        let cur = self.current_time();
        self.base_pos = cur;
        self.anchor = Instant::now();
        self.is_playing = playing;
    }

    pub fn set_playback_rate(&mut self, rate: f64) {
        let next = Self::sanitize_rate(rate);
        if (next - self.playback_rate).abs() > 0.005 {
            let cur = self.current_time();
            self.base_pos = cur;
            self.anchor = Instant::now();
            self.playback_rate = next;
        }
    }

    pub fn reset(&mut self, pos: f64, playing: bool, duration: f64, playback_rate: f64) {
        self.base_pos = pos.max(0.0);
        self.anchor = Instant::now();
        self.is_playing = playing;
        self.duration = duration.max(0.0);
        self.playback_rate = Self::sanitize_rate(playback_rate);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn test_media_clock_extrapolates_past_180s() {
        let mut clock = MediaClock::new();
        clock.reset(0.0, true, 240.0, 1.0);

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let stale_updated_ms = now_ms - 210_000;
        clock.sync_position(0.0, Some(stale_updated_ms), true);

        let cur = clock.current_time();
        assert!(
            (cur - 210.0).abs() < 1.0,
            "Clock should extrapolate past 180s to ~210s, got {cur}"
        );
    }

    #[test]
    fn test_media_clock_freezes_on_pause() {
        let mut clock = MediaClock::new();
        clock.reset(42.5, true, 180.0, 1.0);
        clock.set_playing(false);
        let t1 = clock.current_time();
        std::thread::sleep(Duration::from_millis(30));
        let t2 = clock.current_time();
        assert!((t2 - t1).abs() < 0.001);
    }

    #[test]
    fn test_media_clock_playback_rate_scaling() {
        let mut clock = MediaClock::new();
        clock.reset(10.0, true, 240.0, 1.5);

        // Simulate a 10-second stale SMTC update at 1.5x -> should extrapolate +15.0s -> ~25.0s
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        clock.sync_position(10.0, Some(now_ms - 10_000), true);
        let cur = clock.current_time();
        assert!(
            (cur - 25.0).abs() < 0.5,
            "At 1.5x, 10s lag from 10s should reach ~25s, got {cur}"
        );

        // Switching playback rate mid-song must not jump backwards or forwards
        let before_switch = clock.current_time();
        clock.set_playback_rate(0.75);
        let after_switch = clock.current_time();
        assert!((after_switch - before_switch).abs() < 0.05);
    }
}
