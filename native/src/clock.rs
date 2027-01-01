use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const MIN_OFFSET_MS: i32 = -60_000;
pub const MAX_OFFSET_MS: i32 = 60_000;
pub const MIN_LYRIC_RATE: f64 = 0.55;
pub const MAX_LYRIC_RATE: f64 = 1.85;
const MAX_ANCHORS: usize = 32;

fn default_lyric_rate() -> f64 {
    1.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoSyncSource {
    #[default]
    None,
    YoutubeCc,
    CrossProvider,
    AudioDsp,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeAnchor {
    /// Actual media playback timestamp in seconds (e.g. on a Remix / MV video)
    pub media_sec: f64,
    /// Corresponding lyric timestamp in seconds (inside the reference LRC/TTML)
    pub lyric_sec: f64,
}

/// Independent lyric-timeline warp map supporting:
/// - Wide manual offset (`-60s..+60s`) for long MV intros / DJ intros
/// - Independent `lyric_rate` (`0.55x..1.85x`) for Speed Up / Nightcore / Slowed + Reverb uploads
/// - Piecewise-linear `anchors` for Tap-to-Sync 2-point calibration & skipping DJ drops/cut verses
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricTimeMap {
    #[serde(default = "default_lyric_rate")]
    pub lyric_rate: f64,
    #[serde(default)]
    pub offset_ms: i32,
    #[serde(default)]
    pub anchors: Vec<TimeAnchor>,
    /// True when produced by automatic alignment (YT CC / Cross-Provider / Audio DSP);
    /// user manual adjustments clear this flag so Auto-Sync never overwrites manual tweaks.
    #[serde(default)]
    pub auto_synced: bool,
    /// Provenance of an automatic alignment so YT CC and Audio DSP toggles never clobber each other.
    #[serde(default)]
    pub auto_sync_source: AutoSyncSource,
}

impl Default for LyricTimeMap {
    fn default() -> Self {
        Self {
            lyric_rate: 1.0,
            offset_ms: 0,
            anchors: Vec::new(),
            auto_synced: false,
            auto_sync_source: AutoSyncSource::None,
        }
    }
}

impl LyricTimeMap {
    pub fn sanitize_lyric_rate(rate: f64) -> f64 {
        if rate.is_finite() && rate > 0.05 {
            rate.clamp(MIN_LYRIC_RATE, MAX_LYRIC_RATE)
        } else {
            1.0
        }
    }

    pub fn is_identity(&self) -> bool {
        self.offset_ms == 0
            && (self.lyric_rate - 1.0).abs() < 0.004
            && self.anchors.is_empty()
    }

    pub fn is_user_customized(&self) -> bool {
        !self.auto_synced && !self.is_identity()
    }

    /// Returns the effective automatic-alignment source, migrating legacy persisted entries
    /// (`auto_synced == true` with missing `auto_sync_source`) as `AutoSyncSource::YoutubeCc`.
    pub fn effective_auto_sync_source(&self) -> AutoSyncSource {
        if !self.auto_synced {
            AutoSyncSource::None
        } else if self.auto_sync_source == AutoSyncSource::None {
            AutoSyncSource::YoutubeCc
        } else {
            self.auto_sync_source
        }
    }

    pub fn set_auto_synced(&mut self, source: AutoSyncSource) {
        self.auto_synced = source != AutoSyncSource::None;
        self.auto_sync_source = source;
    }

    pub fn set_offset_ms(&mut self, ms: i32) {
        self.offset_ms = ms.clamp(MIN_OFFSET_MS, MAX_OFFSET_MS);
        self.auto_synced = false;
        self.auto_sync_source = AutoSyncSource::None;
    }

    pub fn set_lyric_rate(&mut self, rate: f64) {
        self.lyric_rate = Self::sanitize_lyric_rate(rate);
        self.auto_synced = false;
        self.auto_sync_source = AutoSyncSource::None;
    }

    /// Inserts a session-only paired pre-drop and post-drop anchor so an audible instrumental / DJ drop
    /// holds cleanly without shifting earlier lines or clearing existing offset/auto-sync provenance.
    pub fn add_session_drop_anchor_pair(
        &mut self,
        drop_start_media: f64,
        drop_end_media: f64,
        hold_lyric_sec: f64,
    ) {
        if !drop_start_media.is_finite()
            || !drop_end_media.is_finite()
            || !hold_lyric_sec.is_finite()
            || drop_start_media < 0.0
            || drop_end_media <= drop_start_media + 0.5
        {
            return;
        }
        let offset_sec = (self.offset_ms as f64) / 1000.0;
        let anchor_lyric = (hold_lyric_sec - offset_sec).max(0.0);
        self.anchors.retain(|a| {
            a.media_sec < drop_start_media - 0.5 || a.media_sec > drop_end_media + 0.5
        });
        self.anchors.push(TimeAnchor {
            media_sec: drop_start_media,
            lyric_sec: anchor_lyric,
        });
        self.anchors.push(TimeAnchor {
            media_sec: drop_end_media,
            lyric_sec: anchor_lyric,
        });
        self.anchors.sort_by(|a, b| a.media_sec.total_cmp(&b.media_sec));
        while self.anchors.len() > MAX_ANCHORS {
            self.anchors.remove(0);
        }
    }

    /// Estimates `lyric_rate` for Speed Up / Slowed / Nightcore uploads when the original
    /// track duration is known. Returns `None` if durations are too close (<4.5% difference)
    /// or outside plausible linear tempo shift bounds (`0.55x..1.85x`).
    pub fn estimate_linear_tempo_rate(orig_dur: f64, media_dur: f64) -> Option<f64> {
        if !orig_dur.is_finite() || !media_dur.is_finite() || orig_dur < 30.0 || media_dur < 30.0 {
            return None;
        }
        let ratio = orig_dur / media_dur;
        if (MIN_LYRIC_RATE..=MAX_LYRIC_RATE).contains(&ratio) && (ratio - 1.0).abs() >= 0.045 {
            Some((ratio * 100.0).round() / 100.0)
        } else {
            None
        }
    }

    /// Adds or updates a Tap-to-Sync anchor `(media_sec, lyric_sec)`.
    /// If this anchor forms a clean tempo pair (`>= 6s` apart with slope in `0.55..=1.85`)
    /// with its neighbor, automatically solves and updates `lyric_rate`, returning `Some(new_rate)`.
    pub fn add_or_update_anchor(&mut self, media_sec: f64, lyric_sec: f64) -> Option<f64> {
        if !media_sec.is_finite() || !lyric_sec.is_finite() || media_sec < 0.0 || lyric_sec < 0.0 {
            return None;
        }
        // Fold any existing raw offset into previously placed anchors before zeroing `offset_ms`
        // so earlier anchored segments stay locked at their exact visual timestamps!
        if self.offset_ms != 0 && !self.anchors.is_empty() {
            let old_off = (self.offset_ms as f64) / 1000.0;
            for a in &mut self.anchors {
                a.lyric_sec = (a.lyric_sec + old_off).max(0.0);
            }
        }
        // Replace an existing anchor if user re-tapped near the same media timestamp (<1.5s),
        // OR corrected an intro/same-occurrence tap (<30s away with no intervening anchor).
        // Never overwrite an earlier anchor when anchoring a repeated chorus later in the song!
        let existing_idx = self.anchors.iter().position(|a| {
            if (a.media_sec - media_sec).abs() < 1.5 {
                return true;
            }
            if (a.lyric_sec - lyric_sec).abs() < 0.35 && (a.media_sec - media_sec).abs() < 30.0 {
                let lo = a.media_sec.min(media_sec);
                let hi = a.media_sec.max(media_sec);
                let has_intervening = self
                    .anchors
                    .iter()
                    .any(|other| other.media_sec > lo + 0.5 && other.media_sec < hi - 0.5);
                return !has_intervening;
            }
            false
        });
        if let Some(i) = existing_idx {
            self.anchors[i].media_sec = media_sec;
            self.anchors[i].lyric_sec = lyric_sec;
        } else {
            self.anchors.push(TimeAnchor {
                media_sec,
                lyric_sec,
            });
            if self.anchors.len() > MAX_ANCHORS {
                self.anchors.remove(0);
            }
        }
        self.anchors.sort_by(|a, b| a.media_sec.total_cmp(&b.media_sec));

        // Reset raw offset when user explicitly anchors so the tapped line lands dead-on immediately
        self.offset_ms = 0;
        self.auto_synced = false;
        self.auto_sync_source = AutoSyncSource::None;

        // Auto-calibrate `lyric_rate` from the closest neighbor >= 6s away (check left then right!)
        let idx = self
            .anchors
            .iter()
            .position(|a| (a.media_sec - media_sec).abs() < 0.001)?;
        let candidates = [
            idx.checked_sub(1).and_then(|i| self.anchors.get(i).copied()),
            self.anchors.get(idx + 1).copied(),
        ];
        for nb in candidates.into_iter().flatten() {
            let dm = (media_sec - nb.media_sec).abs();
            let dl = if media_sec >= nb.media_sec {
                lyric_sec - nb.lyric_sec
            } else {
                nb.lyric_sec - lyric_sec
            };
            if dm >= 6.0 && dl > 2.0 {
                let slope = dl / dm;
                if (MIN_LYRIC_RATE..=MAX_LYRIC_RATE).contains(&slope) {
                    let rounded = (slope * 100.0).round() / 100.0;
                    self.lyric_rate = Self::sanitize_lyric_rate(rounded);
                    return Some(self.lyric_rate);
                }
            }
        }
        None
    }

    /// Maps actual media playback time `media_sec` onto the reference lyric timeline without
    /// clamping negative pre-start timestamps to `0.0` (used by Audio DSP to inspect true
    /// piecewise anchor/tempo shift relative to `offset_ms` even near `t = 0`).
    pub(crate) fn media_to_lyric_unclamped(&self, media_sec: f64) -> f64 {
        let rate = Self::sanitize_lyric_rate(self.lyric_rate);
        let offset_sec = (self.offset_ms as f64) / 1000.0;

        if self.anchors.is_empty() {
            media_sec * rate + offset_sec
        } else if self.anchors.len() == 1 {
            let a0 = self.anchors[0];
            a0.lyric_sec + (media_sec - a0.media_sec) * rate + offset_sec
        } else if media_sec <= self.anchors[0].media_sec {
            let a0 = self.anchors[0];
            let a1 = self.anchors[1];
            let slope = Self::segment_rate(a0, a1, rate);
            a0.lyric_sec + (media_sec - a0.media_sec) * slope + offset_sec
        } else if media_sec >= self.anchors[self.anchors.len() - 1].media_sec {
            let last = self.anchors[self.anchors.len() - 1];
            last.lyric_sec + (media_sec - last.media_sec) * rate + offset_sec
        } else {
            // Find enclosing segment [a_i, a_{i+1}]
            let hi = self
                .anchors
                .partition_point(|a| a.media_sec <= media_sec)
                .clamp(1, self.anchors.len() - 1);
            let a0 = self.anchors[hi - 1];
            let a1 = self.anchors[hi];
            let dm = (a1.media_sec - a0.media_sec).max(0.05);
            let dl = a1.lyric_sec - a0.lyric_sec;
            let seg_slope = dl / dm;

            if (0.62..=1.65).contains(&seg_slope) {
                // Smooth linear tempo warp between two anchors
                a0.lyric_sec + (media_sec - a0.media_sec) * seg_slope + offset_sec
            } else if dl >= 0.0 && seg_slope < 0.62 {
                // Inserted DJ drop / instrumental break: sing at natural `rate`, hold before `a1` during drop!
                let natural = a0.lyric_sec + (media_sec - a0.media_sec) * rate;
                natural.min((a1.lyric_sec - 0.08).max(a0.lyric_sec)) + offset_sec
            } else {
                // Cut verse or repeated chorus jump: sing at natural `rate` from `a0` until `a1` triggers
                a0.lyric_sec + (media_sec - a0.media_sec) * rate + offset_sec
            }
        }
    }

    /// Maps actual media playback time `media_sec` onto the reference lyric timeline.
    /// Smoothly handles:
    /// - Linear speed shifts (`Speed Up` / `Slowed`)
    /// - DJ intro offsets (1 anchor)
    /// - DJ drops / inserted instrumental breaks (`seg_slope < 0.62`: sings at natural `lyric_rate`
    ///   then holds cleanly in the instrumental pause until the next anchor!)
    /// - Cut verses / Chorus jumps (`seg_slope > 1.65`: sings cleanly until jump anchor)
    pub fn media_to_lyric(&self, media_sec: f64) -> f64 {
        self.media_to_lyric_unclamped(media_sec).max(0.0)
    }

    /// Maps a reference lyric timestamp back onto media playback time (used for exporting warped `.lrc`).
    pub fn lyric_to_media(&self, lyric_sec: f64) -> f64 {
        let rate = Self::sanitize_lyric_rate(self.lyric_rate);
        let offset_sec = (self.offset_ms as f64) / 1000.0;
        let shifted = lyric_sec - offset_sec;

        let raw = if self.anchors.is_empty() {
            shifted / rate
        } else if self.anchors.len() == 1 {
            let a0 = self.anchors[0];
            a0.media_sec + (shifted - a0.lyric_sec) / rate
        } else {
            // Monotonic half-open segment lookup `[a0, a1)` so an exact anchor `a1`
            // (after a DJ drop or cut verse) lands cleanly on `a1.media_sec` rather than being
            // pulled back into the previous segment!
            let mut mapped: Option<f64> = None;
            for pair in self.anchors.windows(2) {
                let (a0, a1) = (pair[0], pair[1]);
                if a1.lyric_sec > a0.lyric_sec && shifted >= a0.lyric_sec && shifted < a1.lyric_sec
                {
                    let seg_slope =
                        (a1.lyric_sec - a0.lyric_sec) / (a1.media_sec - a0.media_sec).max(0.05);
                    if (0.62..=1.65).contains(&seg_slope) {
                        mapped = Some(a0.media_sec + (shifted - a0.lyric_sec) / seg_slope);
                    } else {
                        // DJ drop (`< 0.62`) or cut verse (`> 1.65`): sing naturally from `a0`
                        // without ever crossing past `a1.media_sec`!
                        let natural = a0.media_sec + (shifted - a0.lyric_sec) / rate;
                        mapped = Some(natural.min((a1.media_sec - 0.06).max(a0.media_sec)));
                    }
                    break;
                }
            }
            if let Some(m) = mapped {
                m
            } else if shifted < self.anchors[0].lyric_sec {
                let a0 = self.anchors[0];
                let slope = Self::segment_rate(a0, self.anchors[1], rate);
                a0.media_sec + (shifted - a0.lyric_sec) / slope
            } else {
                // Use the anchor with the highest lyric_sec (ties broken by latest media_sec)
                // so a repeated-chorus anchor jumping backward never stretches lyric export!
                let anchor = self
                    .anchors
                    .iter()
                    .copied()
                    .fold(self.anchors[0], |best, cand| {
                        if cand.lyric_sec >= best.lyric_sec {
                            cand
                        } else {
                            best
                        }
                    });
                anchor.media_sec + (shifted - anchor.lyric_sec) / rate
            }
        };

        raw.max(0.0)
    }

    fn segment_rate(a0: TimeAnchor, a1: TimeAnchor, fallback: f64) -> f64 {
        let dm = a1.media_sec - a0.media_sec;
        let dl = a1.lyric_sec - a0.lyric_sec;
        if dm > 0.5 && dl > 0.2 {
            let slope = dl / dm;
            if (0.62..=1.65).contains(&slope) {
                return slope;
            }
        }
        fallback
    }
}

/// High-precision media playback clock with `playbackRate` support and strictly monotonic
/// PLL (phase-locked) drift smoothing so live SMTC/CC sync never jerks words backward.
pub struct MediaClock {
    base_pos: f64,
    anchor: Instant,
    pub is_playing: bool,
    pub duration: f64,
    playback_rate: f64,
    /// Temporary smooth rate multiplier (0.42..=1.65) used to absorb small drift without jumps
    drift_rate_mult: f64,
    /// Wall-clock deadline when `drift_rate_mult` seamlessly returns to 1.0
    drift_until: Option<Instant>,
}

impl MediaClock {
    pub fn new() -> Self {
        Self {
            base_pos: 0.0,
            anchor: Instant::now(),
            is_playing: false,
            duration: 0.0,
            playback_rate: 1.0,
            drift_rate_mult: 1.0,
            drift_until: None,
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
        let now = Instant::now();
        let t = match self.drift_until {
            Some(until) if until > self.anchor => {
                if now <= until {
                    let dt = now.duration_since(self.anchor).as_secs_f64();
                    self.base_pos + dt * self.playback_rate * self.drift_rate_mult
                } else {
                    let dt1 = until.duration_since(self.anchor).as_secs_f64();
                    let dt2 = now.duration_since(until).as_secs_f64();
                    self.base_pos
                        + dt1 * self.playback_rate * self.drift_rate_mult
                        + dt2 * self.playback_rate
                }
            }
            _ => {
                let elapsed = now.duration_since(self.anchor).as_secs_f64();
                self.base_pos + elapsed * self.playback_rate
            }
        };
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
        let delta = target - cur;
        let abs_drift = delta.abs();

        // Hard-snap ONLY on explicit seek/pause or a large timeline discontinuity (>1.35s).
        if force_snap || !self.is_playing || abs_drift > 1.35 {
            self.base_pos = target;
            self.anchor = Instant::now();
            self.drift_rate_mult = 1.0;
            self.drift_until = None;
        } else if abs_drift > 0.12 {
            // Ultra-gentle monotonic PLL catch-up: ignores minor 50-110ms SMTC/YouTube heartbeat
            // transport jitter and gently nudges speed within `0.84x..1.18x` so kinetic words
            // NEVER visibly brake or surge on heartbeats!
            let now = Instant::now();
            self.base_pos = cur;
            self.anchor = now;
            let rate = self.playback_rate.max(0.25);
            let absorb_window = (0.75 + abs_drift * 0.65).clamp(0.75, 1.50);
            let mult = (1.0 + delta / (absorb_window * rate)).clamp(0.84, 1.18);
            let actual_dur = (delta / ((mult - 1.0) * rate)).clamp(0.20, 2.20);
            self.drift_rate_mult = mult;
            self.drift_until = Some(now + Duration::from_secs_f64(actual_dur));
        }
    }

    pub fn set_playing(&mut self, playing: bool) {
        let cur = self.current_time();
        self.base_pos = cur;
        self.anchor = Instant::now();
        self.drift_rate_mult = 1.0;
        self.drift_until = None;
        self.is_playing = playing;
    }

    pub fn playback_rate(&self) -> f64 {
        self.playback_rate
    }

    pub fn set_playback_rate(&mut self, rate: f64) {
        let next = Self::sanitize_rate(rate);
        if (next - self.playback_rate).abs() > 0.005 {
            let cur = self.current_time();
            self.base_pos = cur;
            self.anchor = Instant::now();
            self.drift_rate_mult = 1.0;
            self.drift_until = None;
            self.playback_rate = next;
        }
    }

    pub fn reset(&mut self, pos: f64, playing: bool, duration: f64, playback_rate: f64) {
        self.base_pos = pos.max(0.0);
        self.anchor = Instant::now();
        self.is_playing = playing;
        self.duration = duration.max(0.0);
        self.playback_rate = Self::sanitize_rate(playback_rate);
        self.drift_rate_mult = 1.0;
        self.drift_until = None;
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

    #[test]
    fn test_media_clock_pll_never_rewinds_on_small_lag() {
        let mut clock = MediaClock::new();
        clock.reset(10.0, true, 120.0, 1.0);
        std::thread::sleep(Duration::from_millis(30));

        let before = clock.current_time();
        // Simulate a lagging live caption timestamp (-0.25s behind current clock) without force_snap
        clock.sync_position(before - 0.25, None, false);
        let immediately_after = clock.current_time();
        assert!(
            immediately_after >= before - 0.001,
            "Clock must NOT rewind backward on small lag: before={before:.4}, after={immediately_after:.4}"
        );

        std::thread::sleep(Duration::from_millis(40));
        let later = clock.current_time();
        assert!(
            later > immediately_after,
            "Clock must keep flowing monotonically forward while absorbing lag"
        );
    }

    #[test]
    fn test_piecewise_lyric_time_map_speedup_and_dj_drop() {
        // 1. Auto linear tempo estimate for Speed Up (~1.25x) and Slowed (~0.83x)
        let speed_up = LyricTimeMap::estimate_linear_tempo_rate(240.0, 192.0).unwrap();
        assert!((speed_up - 1.25).abs() < 0.02);
        let slowed = LyricTimeMap::estimate_linear_tempo_rate(200.0, 240.0).unwrap();
        assert!((slowed - 0.83).abs() < 0.02);
        assert!(LyricTimeMap::estimate_linear_tempo_rate(200.0, 204.0).is_none());

        // 2. Two-point Tap-Sync automatically calibrates Speed Up 1.25x + DJ intro offset
        let mut tm = LyricTimeMap::default();
        assert!(tm.add_or_update_anchor(20.0, 10.0).is_none()); // DJ intro: media 20s -> lyric 10s
        let solved = tm.add_or_update_anchor(60.0, 60.0).unwrap(); // 40s media = 50s lyric -> 1.25x
        assert!((solved - 1.25).abs() < 0.01);
        assert!((tm.media_to_lyric(40.0) - 35.0).abs() < 0.05);
        assert!((tm.media_to_lyric(80.0) - 85.0).abs() < 0.05);
        assert!((tm.lyric_to_media(35.0) - 40.0).abs() < 0.05);

        // 3. DJ Drop handling: 30s drop inserted between lyric 60s and lyric 64s -> must NOT stretch slowly!
        let mut drop_map = LyricTimeMap::default();
        drop_map.add_or_update_anchor(10.0, 10.0);
        drop_map.add_or_update_anchor(40.0, 40.0); // rate = 1.0
        drop_map.add_or_update_anchor(75.0, 44.0); // 35s media for 4s lyric -> 31s DJ drop!
        // At media 42s (2s after anchor 2), lyric advances at natural 1.0x -> 42s
        assert!((drop_map.media_to_lyric(42.0) - 42.0).abs() < 0.05);
        // Deep inside the DJ drop (media 60s), lyric holds cleanly just before 44s instead of jumping early
        let during_drop = drop_map.media_to_lyric(60.0);
        assert!((43.8..44.0).contains(&during_drop));
        // Right after drop ends (media 75s -> lyric 44s, media 80s -> lyric 49s)
        assert!((drop_map.media_to_lyric(75.0) - 44.0).abs() < 0.05);
        assert!((drop_map.media_to_lyric(80.0) - 49.0).abs() < 0.05);

        // 4. Reverse `lyric_to_media` for `.lrc` export: anchored line `44.0` right after DJ drop
        //    MUST map to `75.0` (NOT 44.0!), with no 31-second chasm before word 2 (`44.5 -> 75.5`)!
        assert!((drop_map.lyric_to_media(44.0) - 75.0).abs() < 0.05);
        assert!((drop_map.lyric_to_media(44.5) - 75.5).abs() < 0.05);
        assert!(drop_map.lyric_to_media(42.0) < 75.0);

        // 5. Cut verse: lyric 40..80 cut down to media 40..50 -> anchored line 80.0 lands at 50.0,
        //    and skipped interior lines stay clamped strictly BEFORE 50.0 (never interleaving after!)
        let mut cut_map = LyricTimeMap::default();
        cut_map.add_or_update_anchor(40.0, 40.0);
        cut_map.add_or_update_anchor(50.0, 80.0);
        assert!((cut_map.lyric_to_media(80.0) - 50.0).abs() < 0.05);
        assert!(cut_map.lyric_to_media(60.0) < 50.0);

        // 6. Re-tapping the same lyric line replaces the earlier anchor instead of duplicating
        let mut dup_map = LyricTimeMap::default();
        dup_map.add_or_update_anchor(10.0, 10.0);
        dup_map.add_or_update_anchor(25.0, 10.0);
        assert_eq!(dup_map.anchors.len(), 1);
        assert!((dup_map.anchors[0].media_sec - 25.0).abs() < 0.01);
    }

    #[test]
    fn test_repeated_chorus_media_and_export_map() {
        // Song plays 10..50 normally, then at media 90s jumps back to repeat chorus at lyric 20s
        let mut tm = LyricTimeMap::default();
        tm.add_or_update_anchor(10.0, 10.0);
        tm.add_or_update_anchor(50.0, 50.0);
        tm.add_or_update_anchor(90.0, 20.0);

        // Forward playback continues naturally past 50s until 90s, then repeats chorus from 20s
        assert!((tm.media_to_lyric(45.0) - 45.0).abs() < 0.05);
        assert!((tm.media_to_lyric(60.0) - 60.0).abs() < 0.05);
        assert!((tm.media_to_lyric(90.0) - 20.0).abs() < 0.05);
        assert!((tm.media_to_lyric(100.0) - 30.0).abs() < 0.05);

        // Reverse LRC export MUST map lyric >= 50s from the highest-lyric anchor (50 -> 50),
        // NEVER extrapolating backward from the repeated-chorus anchor (90 -> 20 => 120s jump!).
        assert!((tm.lyric_to_media(25.0) - 25.0).abs() < 0.05);
        assert!(
            (tm.lyric_to_media(50.0) - 50.0).abs() < 0.05,
            "lyric 50.0 must map to ~50.0, got {}",
            tm.lyric_to_media(50.0)
        );
        assert!(
            (tm.lyric_to_media(55.0) - 55.0).abs() < 0.05,
            "lyric 55.0 must map to ~55.0, got {}",
            tm.lyric_to_media(55.0)
        );
    }

    #[test]
    fn test_add_anchor_folds_existing_offset_ms() {
        let mut tm = LyricTimeMap::default();
        tm.add_or_update_anchor(10.0, 10.0);
        tm.set_offset_ms(2_000); // Shifts effective lyric timeline +2s
        assert!((tm.media_to_lyric(10.0) - 12.0).abs() < 0.05);

        // Adding a second anchor folds +2s into existing anchor(s) and zeroes offset_ms
        tm.add_or_update_anchor(50.0, 52.0);
        assert_eq!(tm.offset_ms, 0);
        assert!((tm.media_to_lyric(10.0) - 12.0).abs() < 0.05);
        assert!((tm.media_to_lyric(50.0) - 52.0).abs() < 0.05);
    }

    #[test]
    fn test_repeated_chorus_same_lyric_sec_adds_second_anchor_and_extended_tempo_bounds() {
        let mut map = LyricTimeMap::default();
        map.add_or_update_anchor(10.0, 10.0);
        // Same chorus lyric_sec = 10.0 repeats 80 seconds later in a remix/DJ loop!
        map.add_or_update_anchor(90.0, 10.0);
        assert_eq!(
            map.anchors.len(),
            2,
            "Repeated chorus anchor at same lyric_sec must NOT overwrite earlier anchor!"
        );
        assert!((map.media_to_lyric(10.0) - 10.0).abs() < 0.01);
        assert!((map.media_to_lyric(90.0) - 10.0).abs() < 0.01);

        // Advertised 0.55..1.85x auto tempo estimation bounds
        assert_eq!(LyricTimeMap::estimate_linear_tempo_rate(200.0, 125.0), Some(1.60));
        assert_eq!(LyricTimeMap::estimate_linear_tempo_rate(200.0, 310.0), Some(0.65));
    }

    #[test]
    fn test_auto_sync_source_provenance_and_legacy_migration() {
        let legacy_json = r#"{"lyricRate":1.0,"offsetMs":1500,"anchors":[],"autoSynced":true}"#;
        let legacy: LyricTimeMap = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(legacy.effective_auto_sync_source(), AutoSyncSource::YoutubeCc);

        let mut dsp_map = LyricTimeMap {
            offset_ms: -2200,
            ..Default::default()
        };
        dsp_map.set_auto_synced(AutoSyncSource::AudioDsp);
        assert_eq!(dsp_map.effective_auto_sync_source(), AutoSyncSource::AudioDsp);
        assert!(!dsp_map.is_user_customized());

        // Manual edit clears both auto_synced and auto_sync_source
        dsp_map.set_offset_ms(-1000);
        assert!(!dsp_map.auto_synced);
        assert_eq!(dsp_map.effective_auto_sync_source(), AutoSyncSource::None);
        assert!(dsp_map.is_user_customized());
    }

    #[test]
    fn test_session_drop_anchor_pair_preserves_pre_drop_and_locks_post_drop() {
        let mut tm = LyricTimeMap::default();
        tm.set_auto_synced(AutoSyncSource::AudioDsp);
        // 10s audible DJ drop from media 40s..50s while lyric holds at 40s
        tm.add_session_drop_anchor_pair(40.0, 50.0, 40.0);
        assert!((tm.media_to_lyric(20.0) - 20.0).abs() < 0.05);
        assert!((tm.media_to_lyric(45.0) - 40.0).abs() < 0.15);
        assert!((tm.media_to_lyric(50.0) - 40.0).abs() < 0.05);
        assert!((tm.media_to_lyric(60.0) - 50.0).abs() < 0.05);
        assert_eq!(tm.effective_auto_sync_source(), AutoSyncSource::AudioDsp);
    }
}

#[cfg(test)]
pub(crate) fn remix_regression_map() -> LyricTimeMap {
    LyricTimeMap {
        lyric_rate: 1.694,
        anchors: [
            (35.050, 13.105320), (43.470, 28.750000), (50.390, 42.210000),
            (129.022, 161.492080), (137.662, 176.128240), (163.7315556, 230.650000),
            (173.682, 247.5060529), (177.242, 255.724400),
        ].into_iter().map(|(media_sec, lyric_sec)| TimeAnchor { media_sec, lyric_sec }).collect(),
        ..Default::default()
    }
}

#[test]
fn document_old_remix_discontinuity() {
    let map = remix_regression_map();
    let t = map.anchors[5].media_sec;
    let jump = map.media_to_lyric(t) - map.media_to_lyric(t - 0.001);
    assert!((jump - 10.36).abs() < 0.01);
    assert_eq!(map.media_to_lyric(20.0), 0.0);
}
