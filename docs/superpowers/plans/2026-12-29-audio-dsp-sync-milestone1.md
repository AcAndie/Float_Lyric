# Audio DSP Lyric Sync (Milestone 1) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver Milestone 1 of Float Lyric's 100% pure-Rust, zero-AI Audio DSP Sync engine: Windows WASAPI Process-Tree Loopback capture, STFT Mid-Side + Harmonicity vocal detection $V(t)$, context-aware live offset/intro lock (`±30s` / `±4s`), mute-safe instrumental pause gate, vocal-gated pacing for Plain lyrics, Kinetic voice reactivity, and native Tray Menu + Extension Popup controls. *(Milestone 2 — passive syllable DP word learner & `dsp_word_cache` — will get its own plan after Milestone 1's $V(t)$ is verified and tuned on real music, per Approach A.)*

**Architecture:** Split cleanly into two new Rust modules — `native/src/dsp_sync.rs` (100% safe, Win32-free DSP & alignment logic, fully unit-testable on synthetic audio) and `native/src/audio_capture.rs` (dedicated `fl-audio` OS thread owning WASAPI Process-Tree Loopback COM lifecycle, strict process isolation, and lock-free `AtomicU32` `vocal_energy`) — integrated into `AppState`, `LyricTimeMap` (with `AutoSyncSource` provenance), `RenderSnapshot`, `menu.rs`, `bridge_http.rs`, and `youtube-extension/popup.*`.

**Tech Stack:** Rust 2021, `windows = "0.58"` (WASAPI Process Loopback, `IAudioSessionManager2`, `CreateToolhelp32Snapshot`, `Direct2D`), `serde`/`serde_json`, `tokio` unbounded channels (`WakeSender`), Chrome Extension HTML/JS.

**Spec:** [2026-12-29-audio-dsp-sync-design.md](file:///H:/Vibecode/Float_lyric/docs/superpowers/specs/2026-12-29-audio-dsp-sync-design.md)

---

## Global Constraints

- **Platform:** Windows 10 Version 2004 (Build `>= 19041`) / Windows 11 for `VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`; graceful `0% CPU` standby on older builds.
- **Zero AI & Zero New DSP Crates:** 100% pure Rust DSP (internal radix-2 FFT); add only needed `windows = "0.58"` Cargo features, zero third-party FFT/DSP crates.
- **Strict Process-Tree Isolation:** Only `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` is permitted — **never** fall back to default render endpoint (system-wide) loopback.
- **Resource Budget:** Release binary size delta `<= 300 KB` (total `<= 2.8 MB`), active RAM `<= 4 MB`, active CPU `<= 2–3%` on `fl-audio`, and **`0% CPU`** whenever paused, stopped, hidden (`!visible`), fullscreen-hidden (`fullscreen_hidden`), disabled, or unneeded.
- **Privacy:** Output playback loopback only (never microphone); PCM samples stay in ephemeral RAM ring buffers and are never written to disk.
- **Non-Destructive Priority:** Never overwrite manual `.lrc` overrides, user-customized `LyricTimeMap`, confirmed `YoutubeCc` alignments, or native word-level formats (`TTML`, `YRC`, `KRC`).
- **Build & Lint Gate:** Every Rust change must compile cleanly and pass `cargo test --manifest-path native/Cargo.toml` and `cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`.
- **Git Hygiene:** The repository has pre-existing uncommitted files; every commit step must stage **only** the exact files modified by that task (never `git add -A`).

## Review Focus

The 5 highest-risk failure modes implied by the spec, each pinned by explicit unit tests in its owning task:

1. **Non-finite (`NaN`/`±Inf`) or odd-length PCM buffers from audio driver glitches** → `VocalFrontEnd` sanitizes non-finite inputs, ignores trailing incomplete samples safely, and guarantees finite outputs clamped to `[0.0, 1.0]` (*Task 2*).
2. **Rapid track switches, backward `media_t` seeks, and periodic chorus aliasing mid-song** → `LiveDspAligner` flushes correlation buffers on `|Δmedia_t - dt| > 0.6s`, drops `started_near_beginning` on mid-song seeks, and enforces `±4.0s` mid-song bounds + `0.18s` hysteresis (*Task 3*).
3. **Player/tab mute (`RMS < -55 dBFS`) vs. real instrumental DJ drops & long quiet tracks** → `VocalPauseGate` and `PlainVocalPacer` require `is_audible_audio == true`, immediately bypass/release on digital silence, never create anchors from mute intervals, and cap holds at `45s` (*Task 4*).
4. **Legacy `native_config.json` migration & cross-toggle isolation** → Missing `auto_sync_with_audio` defaults to `true`; legacy `auto_synced: true` with missing `auto_sync_source` resolves as `YoutubeCc`; toggling YT CC off never wipes an `AudioDsp` lock and vice versa (*Task 1*, *Task 7*).
5. **Unsupported Windows build (`< 19041`), player process exit, `AUDCLNT_E_DEVICE_INVALIDATED`, or unmatched PID** → `audio_capture.rs` releases all COM handles, never opens default endpoint loopback, reports `StandbyNoTarget`, and parks at `0% CPU` (*Task 5*).

---

## File Map

| File | Responsibility |
|---|---|
| `native/src/clock.rs` | Add `AutoSyncSource` enum, `auto_sync_source` field + legacy migration helper on `LyricTimeMap`, and session-only paired DJ-drop anchor helper. |
| `native/src/align.rs` | Stamp `AutoSyncSource::YoutubeCc` and `AutoSyncSource::CrossProvider` on produced `LyricTimeMap`s. |
| `native/src/config.rs` | Add `auto_sync_with_audio: bool` (serde default `true`) to `AppConfig`. |
| `native/src/dsp_sync.rs` *(new)* | Pure-Rust radix-2 FFT, `VocalFrontEnd` (Mid-Side masking + 4 singing features + `is_audible_audio`), `LiveDspAligner` (`±30s` Intro / `±4s` Mid), `VocalPauseGate`, `PlainVocalPacer`. |
| `native/Cargo.toml` | Enable minimal `windows` 0.58 features for WASAPI Process Loopback, session enumeration, toolhelp, Appx AUMID, and OS build check. |
| `native/src/audio_capture.rs` *(new)* | `fl-audio` thread, `AudioCaptureController`, target PID resolution via `IAudioSessionManager2` + parent process tree, `ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK)`, strict no-fallback policy, lock-free `vocal_energy`. |
| `native/src/renderer/mod.rs` & `native/src/renderer/kinetic.rs` | Add `vocal_energy: f32` to `RenderSnapshot`; subtle orb glow (`+22%`) & active word bloom (`+7%`) when `fx_enabled == true`. |
| `native/src/state/mod.rs`, `events.rs`, `menu_actions.rs`, `remote.rs`, `main.rs`, `window.rs` | Wire `AudioCaptureController`, `DspSyncEvent` wakeup, 2.5s YT CC grace window, hidden/fullscreen zero-CPU shutdown, smooth offset easing, `effective_lyric_time()` Pause Gate / Plain Pacing integration, provenance-safe toggle/reset, `sync_status_badge`, diagnostics, sleep-resume, and clean shutdown. |
| `native/src/menu.rs`, `native/src/bridge_http.rs` | Add `CMD_TOGGLE_AUTO_SYNC_AUDIO = 1096` and `auto_sync_with_audio` JSON fields. |
| `youtube-extension/popup.html`, `youtube-extension/popup.js` | Add `#chkAutoSyncAudio` toggle below `#chkAutoSyncCc` in Settings tab. |

---

### Task 1: Auto-Sync Provenance (`clock.rs`, `align.rs`) & Config Flag (`config.rs`)

**Files:**
- Modify: `native/src/clock.rs:14-90`, `native/src/clock.rs:420-648`
- Modify: `native/src/align.rs` (where `time_map.auto_synced = true` is set in `align_synced_to_cc_prepared`, `align_plain_to_cc_prepared`, and `calibrate_timing_across_providers`)
- Modify: `native/src/config.rs:245-345`, `native/src/config.rs` (tests)

**Interfaces:**
- Produces in `crate::clock`:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum AutoSyncSource { #[default] None, YoutubeCc, CrossProvider, AudioDsp }`
  - `LyricTimeMap.auto_sync_source: AutoSyncSource` (`#[serde(default)]`)
  - `impl LyricTimeMap`:
    - `pub fn effective_auto_sync_source(&self) -> AutoSyncSource` (returns `YoutubeCc` for legacy `auto_synced == true && auto_sync_source == None`; `None` if `!auto_synced`)
    - `pub fn set_auto_synced(&mut self, source: AutoSyncSource)` (sets `auto_synced = source != AutoSyncSource::None` and `auto_sync_source = source`)
    - `pub fn set_offset_ms(&mut self, ms: i32)`, `set_lyric_rate`, `add_or_update_anchor` must also clear `auto_sync_source = AutoSyncSource::None`
    - `pub fn add_session_drop_anchor_pair(&mut self, drop_start_media: f64, drop_end_media: f64, hold_lyric_sec: f64)` (inserts paired `(drop_start_media, hold_lyric_sec)` and `(drop_end_media, hold_lyric_sec)` keeping anchors sorted & bounded by `MAX_ANCHORS` without altering `auto_synced`/`auto_sync_source` or clearing `offset_ms`)
- Produces in `crate::config`:
  - `AppConfig.auto_sync_with_audio: bool` (`#[serde(default = "default_true")]`, default `true`)

- [ ] **Step 1: Write failing tests in `clock.rs` and `config.rs`**

Add unit tests in `native/src/clock.rs`:
```rust
#[test]
fn test_auto_sync_source_provenance_and_legacy_migration() {
    let legacy_json = r#"{"lyricRate":1.0,"offsetMs":1500,"anchors":[],"autoSynced":true}"#;
    let legacy: LyricTimeMap = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(legacy.effective_auto_sync_source(), AutoSyncSource::YoutubeCc);

    let mut dsp_map = LyricTimeMap::default();
    dsp_map.offset_ms = -2200;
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
    tm.offset_ms = 0;
    tm.set_auto_synced(AutoSyncSource::AudioDsp);
    // 10s audible DJ drop from media 40s..50s while lyric holds at 40s
    tm.add_session_drop_anchor_pair(40.0, 50.0, 40.0);
    assert!((tm.media_to_lyric(20.0) - 20.0).abs() < 0.05);
    assert!((tm.media_to_lyric(45.0) - 40.0).abs() < 0.15);
    assert!((tm.media_to_lyric(50.0) - 40.0).abs() < 0.05);
    assert!((tm.media_to_lyric(60.0) - 50.0).abs() < 0.05);
    assert_eq!(tm.effective_auto_sync_source(), AutoSyncSource::AudioDsp);
}
```
And in `native/src/config.rs` tests:
```rust
#[test]
fn test_config_auto_sync_with_audio_defaults_true_for_legacy_json() {
    let cfg: AppConfig = serde_json::from_str("{}").unwrap();
    assert!(cfg.auto_sync_with_audio);
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --manifest-path native/Cargo.toml test_auto_sync_source_provenance`
Expected: FAIL to compile (`AutoSyncSource` / `auto_sync_with_audio` not found).

- [ ] **Step 3: Implement provenance in `clock.rs`, stamp in `align.rs`, and add config field in `config.rs`**

- In `native/src/clock.rs`:
  - Define `AutoSyncSource` and add `#[serde(default)] pub auto_sync_source: AutoSyncSource` to `LyricTimeMap` (default `AutoSyncSource::None`).
  - Implement `effective_auto_sync_source`, `set_auto_synced`, and `add_session_drop_anchor_pair` (note: in `media_to_lyric`, verify that when `a0.lyric_sec == a1.lyric_sec` and `dm > 0`, `seg_slope == 0.0 < 0.62`, so adjust the `dl > 0.0 && seg_slope < 0.62` branch to `dl >= 0.0 && seg_slope < 0.62` so a flat hold `(40.0, 40.0) -> (50.0, 40.0)` clamps cleanly at `40.0` during `[40, 50]` instead of advancing at `rate`!).
  - Clear `self.auto_sync_source = AutoSyncSource::None` inside `set_offset_ms`, `set_lyric_rate`, and `add_or_update_anchor`.
- In `native/src/align.rs`:
  - Replace every `time_map.auto_synced = true;` with `time_map.set_auto_synced(AutoSyncSource::YoutubeCc);` (in `align_synced_to_cc_prepared` & `align_plain_to_cc_prepared`) and `time_map.set_auto_synced(AutoSyncSource::CrossProvider);` (in `calibrate_timing_across_providers`).
- In `native/src/config.rs`:
  - Add `#[serde(default = "default_true")] pub auto_sync_with_audio: bool` directly below `auto_sync_with_cc` in `AppConfig` and initialize to `true` in `AppConfig::default()`.

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --manifest-path native/Cargo.toml clock::tests; cargo test --manifest-path native/Cargo.toml align::tests; cargo test --manifest-path native/Cargo.toml config::tests`
Expected: PASS (all existing + 3 new tests green).

- [ ] **Step 5: Commit**

```powershell
git add native/src/clock.rs native/src/align.rs native/src/config.rs
git commit -m "feat(sync): add AutoSyncSource provenance to LyricTimeMap and auto_sync_with_audio config"
```

---

### Task 2: Pure-Rust FFT & Vocal Activity Front-End (`native/src/dsp_sync.rs` — Part 1)

**Files:**
- Create: `native/src/dsp_sync.rs`
- Modify: `native/src/main.rs:1-18` (add `mod dsp_sync;`)

**Interfaces:**
- Produces in `crate::dsp_sync`:
  - `pub const DSP_FRAME_SIZE: usize = 2048;`
  - `pub const DSP_TARGET_HOP_HZ: f64 = 50.0;` (20ms hop: `960` @ 48 kHz, `882` @ 44.1 kHz, general `(sample_rate as f64 / 50.0).round() as usize`)
  - `pub const AUDIBLE_SILENCE_DBFS: f32 = -55.0;`
  - `#[derive(Debug, Clone, Copy, Default)] pub struct VocalFrame { pub media_t: f64, pub is_audible_audio: bool, pub vocal_prob: f32, pub vocal_energy: f32, pub onset_flux: f32 }`
  - `pub struct VocalFrontEnd`
  - `impl VocalFrontEnd`:
    - `pub fn new(sample_rate: u32) -> Self`
    - `pub fn reset(&mut self)`
    - `pub fn push_stereo_interleaved(&mut self, samples: &[f32], end_media_t: f64, out: &mut Vec<VocalFrame>)` (sanitizes non-finite samples to `0.0`, ignores trailing odd sample safely, emits one `VocalFrame` per 20ms hop with exact back-interpolated `media_t` for multi-hop chunks)

- [ ] **Step 1: Write failing tests in `native/src/dsp_sync.rs`**

Add `#[cfg(test)] mod tests` with deterministic synthetic stereo PCM generators (48 kHz, 2ch interleaved):
- `test_vocal_frontend_separates_centered_singing_from_stereo_drums_and_silence`:
  - Feed 2.5s of stereo-panned sub-bass (`70 Hz`) + wide side-panned broadband noise/percussion impulses (`L = +noise, R = -noise`), assert steady-state mean `vocal_prob <= 0.25` and `is_audible_audio == true`.
  - Feed 2.5s of centered harmonic vocal (`F0 = 260 Hz` with 2nd–5th harmonics modulated by a `4.0 Hz` syllable envelope `0.5 + 0.5*sin(2π*4*t)`, `L == R`) mixed with `-12 dB` stereo side accompaniment, assert steady-state mean `vocal_prob >= 0.70` and `vocal_energy >= 0.35`.
  - Feed 0.5s of digital silence (`0.0`), assert `is_audible_audio == false` and `vocal_prob == 0.0` and `vocal_energy == 0.0`.
- `test_vocal_frontend_mono_track_bypass`:
  - Feed 2.0s of pure mono singing (`L == R`, `side == 0`) with 4 Hz syllable modulation, assert mean `vocal_prob >= 0.70` (verifies center mask bypasses cleanly instead of collapsing on mono).
- `test_vocal_frontend_sanitizes_nan_inf_and_odd_length`:
  - Feed slice containing `f32::NAN`, `f32::INFINITY`, `f32::NEG_INFINITY` and odd slice length `4097`; assert no panic and every emitted `VocalFrame` has finite `vocal_prob` & `vocal_energy` in `0.0..=1.0` and finite `onset_flux >= 0.0`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --manifest-path native/Cargo.toml dsp_sync::tests`
Expected: FAIL (`dsp_sync` empty / unimplemented).

- [ ] **Step 3: Implement radix-2 FFT & `VocalFrontEnd` in `native/src/dsp_sync.rs`**

Implementation details pinned by spec Section 6.3:
- Pure-Rust in-place iterative radix-2 Cooley-Tukey FFT on pre-allocated `Vec<(f32, f32)>` of length `DSP_FRAME_SIZE = 2048` + precomputed Hann window (zero heap allocations per hop).
- Split interleaved stereo `(l, r)` into `mid = 0.5 * (l + r)` and `side = 0.5 * (l - r)`.
- Compute broadband stereo RMS `rms = sqrt(mean(0.5*(l^2 + r^2)))`; `is_audible_audio = rms >= 10f32.powf(AUDIBLE_SILENCE_DBFS / 20.0)` (~`0.001778`). When `!is_audible_audio`, push zeroed modulation history, decay `vocal_prob` / `vocal_energy` to `0.0` immediately, emit frame with `is_audible_audio: false`.
- Mono bypass: if `rms_side < 0.05 * rms_mid`, `w_center(k) = 1.0`, else `w_center(k) = ((m_mag - 0.85 * s_mag) / (m_mag + 1e-6)).clamp(0.0, 1.0)`.
- Band limits: `180–3800 Hz` vocal range, `300–3400 Hz` core formant range; exclude `< 160 Hz` and `> 4500 Hz`.
- Four features:
  1. `e_ratio`: center-masked power in `300–3400 Hz` over total frame power, scaled with slow asymmetric adaptive floor tracker (fast attack / slow decay).
  2. `harm`: YIN-style CMNDF minimum over integer lags corresponding to `F0 ∈ [85 Hz, 900 Hz]` computed on a 2x/4x decimated band-limited (`180–2000 Hz`, single-pole IIR HPF+LPF) mid buffer (keeps lag scan ~50–150 ops/frame = negligible CPU!). Map `1.0 - cmndf_min` clamped to `[0, 1]`.
  3. `tonal`: `1.0 - (exp(mean(ln(P_k + eps))) / (mean(P_k) + eps))` over center-masked `300–3400 Hz` bins.
  4. `mod_score`: 50-frame (1.0s) rolling buffer of `ln(vocal_band_energy + 1e-6)`, evaluating 5-bin Goertzel/DFT power at `3, 4, 5, 6, 7 Hz` divided by total AC variance of the 1.0s envelope.
- Weighted fusion into raw score, smoothed with asymmetric EMA (`attack ≈ 60ms` / 3 hops, `release ≈ 180ms` / 9 hops) → `vocal_prob` (`0..=1`); `vocal_energy = (vocal_prob * norm_loudness).clamp(0.0, 1.0)`.
- `onset_flux`: half-wave rectified positive spectral flux `sum_k max(0, mag_masked(k) - prev_mag_masked(k))` across `300–3400 Hz`.

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --manifest-path native/Cargo.toml dsp_sync::tests; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: PASS, 0 warnings.

- [ ] **Step 5: Commit**

```powershell
git add native/src/dsp_sync.rs native/src/main.rs
git commit -m "feat(dsp): add pure-Rust STFT Mid-Side and harmonicity VocalFrontEnd"
```

---

### Task 3: Live Offset, Intro Lock & Mid-Song Micro-Refinement (`native/src/dsp_sync.rs` — Part 2)

**Files:**
- Modify: `native/src/dsp_sync.rs`

**Interfaces:**
- Consumes: `VocalFrame`, `crate::lrc::SyncedLine`
- Produces in `crate::dsp_sync`:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum DspLockKind { IntroLock, MidRefinement, Verified }`
  - `#[derive(Debug, Clone, Copy, PartialEq)] pub struct DspLockUpdate { pub offset_sec: f64, pub confidence: f32, pub kind: DspLockKind }`
  - `pub struct VocalMaskTemplate` (`pub fn from_lines(lines: &[SyncedLine], duration_sec: f64) -> Self`, `pub fn sample_at(&self, lyric_t: f64) -> f32`)
  - `pub struct LiveDspAligner`
  - `impl LiveDspAligner`:
    - `pub fn new(template: VocalMaskTemplate, first_line_start: f64, initial_offset_sec: f64, start_in_mid_mode: bool) -> Self`
    - `pub fn reset_for_seek(&mut self, current_offset_sec: f64, new_media_t: f64)` (flushes rolling `V(t)` buffer; sets `started_near_beginning = false` if `new_media_t > 5.0`)
    - `pub fn push_frame(&mut self, frame: VocalFrame) -> Option<DspLockUpdate>` (tracks continuity, triggers Intro Lock `±30.0s` or Mid-Song Micro-Refinement `±4.0s`, enforces all correlation/margin/hysteresis gates)

- [ ] **Step 1: Write failing tests in `native/src/dsp_sync.rs`**

Add unit tests exercising `LiveDspAligner`:
- `test_live_aligner_locks_long_mv_intro_within_250ms`:
  - Build a synthetic `SyncedLine` song (first vocal at `lyric_t = 4.0s`, alternating 3.0s lines and 1.2s–4.0s gaps across 90s).
  - Simulate an MV with `+14.2s` extra intro (so real singing starts at `media_t = 18.2s`, meaning `offset = lyric_t - media_t = -14.2s`).
  - Feed 50 Hz `VocalFrame`s from `media_t = 0.0..36.0s`; assert `LiveDspAligner` emits `DspLockKind::IntroLock` with `(update.offset_sec - (-14.2)).abs() <= 0.25`.
- `test_live_aligner_mid_song_never_jumps_beyond_4s_on_repeated_chorus`:
  - Build a song with identical chorus singing patterns at `20..40s` and `60..80s`.
  - Initialize `LiveDspAligner` in mid-song mode (`start_in_mid_mode = true`, `initial_offset_sec = 0.0`) and feed vocal frames from `media_t = 58.0..82.0s` shifted by `+1.1s`.
  - Assert every emitted `DspLockUpdate` satisfies `(update.offset_sec - 0.0).abs() <= 4.0` and converges near `+1.1s` (within `±0.25s`), never jumping `-40s` to chorus 1.
- `test_live_aligner_seek_flushes_buffer_and_hysteresis_blocks_micro_jitter`:
  - Verify a jump `media_t: 30.0 -> 75.0` flushes history cleanly without false lock, and once locked at `0.0s`, a tiny `0.10s` drift (`< 0.18s` hysteresis) emits `None`.
- `test_live_aligner_warm_starts_persisted_dsp_offset_in_mid_mode`:
  - Initialize with `initial_offset_sec = -12.0`, `start_in_mid_mode = true` (Play #2 persisted `AudioDsp` map); feed `media_t = 0.0..28.0s` matching `-12.0s` offset, verify it does NOT discard `-12.0s` or run `±30s` jump, only emits `Verified` or stays within `±4.0s` of `-12.0s`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --manifest-path native/Cargo.toml dsp_sync::tests::test_live_aligner`
Expected: FAIL (`LiveDspAligner` not defined).

- [ ] **Step 3: Implement `VocalMaskTemplate` and `LiveDspAligner` in `native/src/dsp_sync.rs`**

Pin all spec Section 6.4 values:
- `VocalMaskTemplate`: 50 Hz (`0.02s`) bins; `1.0` inside `[line.start_time, line.end_time]`, `0.0` in gaps, `0.10s` (5-bin) linear ramps at line boundaries.
- Continuity check: if `|frame.media_t - prev_media_t - 0.02| > 0.60`, call `reset_for_seek`.
- Ignore muted frames (`!frame.is_audible_audio`) in correlation sums (do not count muted silence as non-vocal evidence).
- **Intro Lock (`±30.0s`):** Only while `started_near_beginning && !has_locked`. Eligible once either: (a) first sustained vocal entry (`V(t) >= 0.55` for `>= 0.45s` after `>= 1.0s` audible non-vocal intro) + `>= 10.0s` of activity with `>= 2` vocal-pause transitions, OR (b) `>= 18.0s` of audible playback with singing. Coarse grid `0.08s` over `[-30.0, +30.0]` → fine `0.02s` around top peaks, combining normalized zero-mean Pearson/cosine overlap of `V(t)` vs `L(t + Δ)` + small onset bonus (`+0.12`) when `first_vocal_media_t + Δ` matches `first_line_start` within `±0.5s`. Accept iff `best_score >= 0.48` AND `(best_score - second_best_far_peak) >= 0.08` (where `|Δ_1 - Δ_2| >= 1.5s`).
- **Mid-Song Micro-Refinement (`±4.0s`):** Rolling `20.0s` window evaluated every `2.0s` once `>= 12.0s` of audible frames accumulated. Search `Δ ∈ [cur_offset - 4.0, cur_offset + 4.0]` (step `0.04s` → fine `0.02s`). Accept iff `best_score >= 0.52`, margin `>= 0.07`, and `|Δ - cur_offset| >= 0.18` (or emit `Verified` once if already within `±0.14s` and never reported locked).

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --manifest-path native/Cargo.toml dsp_sync::tests; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: PASS.

- [ ] **Step 5: Commit**

```powershell
git add native/src/dsp_sync.rs
git commit -m "feat(dsp): add VocalMaskTemplate and context-aware LiveDspAligner"
```

---

### Task 4: Mute-Safe Instrumental Pause Gate & Plain Vocal-Gated Pacing (`native/src/dsp_sync.rs` — Part 3)

**Files:**
- Modify: `native/src/dsp_sync.rs`

**Interfaces:**
- Consumes: `VocalFrame`, `crate::lrc::SyncedLine`
- Produces in `crate::dsp_sync`:
  - `#[derive(Debug, Clone, Copy, PartialEq)] pub enum PauseGateEvent { HoldAt { lyric_sec: f64 }, Release { drop_anchor: Option<(f64, f64, f64)> } }` (where `drop_anchor = Some((drop_start_media, drop_end_media, hold_lyric_sec))` iff audible instrumental break lasted `>= 4.0s`)
  - `pub struct VocalPauseGate`:
    - `pub fn new() -> Self`
    - `pub fn reset(&mut self)`
    - `pub fn update(&mut self, frame: VocalFrame, mapped_lyric_t: f64, lyric_expects_vocal: bool, next_line_start: Option<f64>) -> Option<PauseGateEvent>`
    - `pub fn active_hold_lyric_sec(&self) -> Option<f64>`
  - `pub struct PlainVocalPacer`:
    - `pub fn new(total_lyric_span: f64, track_duration: f64) -> Self`
    - `pub fn reset_for_seek(&mut self, new_media_t: f64)`
    - `pub fn update(&mut self, frame: VocalFrame, dt_sec: f64) -> f64` (returns paced `plain_vocal_pos: f64`)
    - `pub fn current_pos(&self) -> f64`

- [ ] **Step 1: Write failing tests in `native/src/dsp_sync.rs`**

Add unit tests covering all spec Section 6.4/6.5 invariants + Review Focus #3:
- `test_pause_gate_holds_audible_dj_drop_and_emits_paired_anchor`:
  - Feed audible singing (`V=0.8`) then `12.0s` of audible non-vocal instrumental (`is_audible_audio=true, V=0.10`) while `lyric_expects_vocal == true`, then resume singing (`V=0.75` for `0.30s`).
  - Assert `HoldAt` triggers after `~2.8s` of non-vocal audio, stays held during the drop, and emits `Release { drop_anchor: Some((start, end, hold_sec)) }` with `(end - start) >= 4.0`.
- `test_pause_gate_bypasses_and_releases_on_digital_silence_mute`:
  - Feed `10.0s` of muted audio (`is_audible_audio=false, V=0.0`) → assert `HoldAt` NEVER fires and `active_hold_lyric_sec() == None`.
  - Also test entering an audible hold for `5.0s` and then muting (`is_audible_audio=false`) → assert immediate `Release { drop_anchor: None }` (never creates a shift anchor from mute!).
- `test_pause_gate_caps_hold_at_45s`:
  - Feed `50.0s` of continuous audible instrumental without vocals → assert hold releases automatically at `45.0s` with `drop_anchor: None`.
- `test_plain_vocal_pacer_waits_for_intro_freezes_on_audible_break_and_ignores_mute`:
  - Feed `8.0s` audible non-vocal intro → assert `current_pos() == 0.0`.
  - Feed `5.0s` singing (`V=0.75`) → assert `current_pos()` advances smoothly (`> 3.0`).
  - Feed `6.0s` audible non-vocal break (`V=0.10`) → assert `current_pos()` freezes after `2.5s` until singing resumes.
  - Feed `6.0s` muted digital silence (`is_audible_audio=false`) → assert `current_pos()` continues advancing normally (never freezes when muted).
  - Call `reset_for_seek(90.0)` on a `180.0s` track → assert `current_pos()` re-anchors proportionally near `50%` of `total_lyric_span`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --manifest-path native/Cargo.toml dsp_sync::tests::test_pause_gate`
Expected: FAIL (`VocalPauseGate` / `PlainVocalPacer` not defined).

- [ ] **Step 3: Implement `VocalPauseGate` and `PlainVocalPacer` in `native/src/dsp_sync.rs`**

Pin exact spec constants:
- `VocalPauseGate`:
  - Engage when `frame.is_audible_audio && frame.vocal_prob < 0.22` continuously for `>= 2.8s` AND `lyric_expects_vocal`. Hold lyric time at `(next_line_start.unwrap_or(mapped_lyric_t) - 0.08).max(0.0)` (clamped to never jump backward past `mapped_lyric_t`).
  - On `!frame.is_audible_audio`: reset non-vocal timer; if currently holding, immediately emit `Release { drop_anchor: None }`.
  - On continuous hold duration `>= 45.0s`: release with `drop_anchor: None`.
  - On vocal return (`frame.is_audible_audio && frame.vocal_prob >= 0.48` for `>= 0.20s`): emit `Release { drop_anchor }`, populating `Some((drop_start_media, frame.media_t, hold_lyric_sec))` iff `(frame.media_t - drop_start_media) >= 4.0`.
- `PlainVocalPacer`:
  - Starts in `WaitingForIntro` (`pos = 0.0`); exits once `is_audible_audio && vocal_prob >= 0.50` for `>= 0.35s` OR after `45.0s` cap OR immediately if `!is_audible_audio` (muted).
  - Once active, advances `pos` at `dt * pace_rate` (`pace_rate` estimated from remaining lyric span vs remaining track duration, clamped to `0.65..=1.35`), freezes when `is_audible_audio && vocal_prob < 0.22` for `>= 2.5s` (capped at `45.0s`), resumes on `vocal_prob >= 0.48` for `>= 0.20s`, and advances normally whenever `!is_audible_audio`.

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --manifest-path native/Cargo.toml dsp_sync::tests; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: PASS.

- [ ] **Step 5: Commit**

```powershell
git add native/src/dsp_sync.rs
git commit -m "feat(dsp): add mute-safe VocalPauseGate and PlainVocalPacer"
```

---

### Task 5: Windows Process-Tree Loopback Capture Engine (`native/Cargo.toml`, `native/src/audio_capture.rs`)

**Files:**
- Modify: `native/Cargo.toml:18-45` (add `windows` 0.58 features)
- Create: `native/src/audio_capture.rs`
- Modify: `native/src/main.rs:1-18` (add `mod audio_capture;`)

**Interfaces:**
- Consumes: `crate::dsp_sync::*`, `crate::lrc::SyncedLine`, `crate::window::WakeSender`
- Produces in `crate::audio_capture`:
  - `#[derive(Debug, Clone, PartialEq, Eq)] pub enum AudioCaptureState { Idle, Listening { app_label: String }, StandbyNoTarget, StandbyUnsupportedOs }`
  - `#[derive(Debug, Clone)] pub enum DspSyncEvent { StateChanged(AudioCaptureState), LockUpdated { track_gen: u64, update: DspLockUpdate }, PauseGate { track_gen: u64, event: PauseGateEvent }, PlainPos { track_gen: u64, lyric_sec: f64 } }`
  - `#[derive(Debug, Clone)] pub struct DspTrackSession { pub track_gen: u64, pub smtc_app_id: String, pub ext_driving: bool, pub is_plain: bool, pub duration_sec: f64, pub initial_offset_sec: f64, pub start_in_mid_mode: bool, pub media_anchor_sec: f64, pub playback_rate: f64, pub lines: Vec<SyncedLine> }`
  - `pub struct AudioCaptureController`:
    - `pub fn spawn(event_tx: WakeSender<DspSyncEvent>) -> (Self, Arc<AtomicU32>)` (returns controller + shared `vocal_energy` bits `AtomicU32`; spawns `fl-audio` thread with 512 KB stack parked immediately at `0% CPU`)
    - `pub fn start_session(&self, session: DspTrackSession)`
    - `pub fn sync_clock(&self, track_gen: u64, media_t: f64, playback_rate: f64, is_seek: bool)`
    - `pub fn stop_capture(&self)` (closes WASAPI handles, zeroes `vocal_energy`, parks thread at `0% CPU`)
    - `pub fn notify_resume(&self)` (triggers clean COM teardown & re-resolve after sleep/hibernate)
    - `pub fn shutdown(&self)`

- [ ] **Step 1: Add `windows` features in `native/Cargo.toml` and write failing unit tests in `native/src/audio_capture.rs`**

In `native/Cargo.toml`, add to `windows` features:
- `"implement"`
- `"Win32_Media_Audio"`
- `"Win32_Storage_Packaging_Appx"`
- `"Win32_System_Com_StructuredStorage"`
- `"Win32_System_Diagnostics_ToolHelp"`
- `"Win32_System_SystemInformation"`
- `"Win32_System_Variant"`

In `native/src/audio_capture.rs`, add pure-Rust unit tests for the target-matching and OS-gate helpers (Review Focus #5):
- `test_windows_build_supports_process_loopback`: asserts `build_supports_process_loopback(19040) == false`, `build_supports_process_loopback(19041) == true`, `build_supports_process_loopback(22631) == true`.
- `test_match_audio_session_candidates_strict_isolation`:
  - Given mock session list `[Spotify.exe (Active), Discord.exe (Active), Game.exe (Active)]` and `smtc_app_id = "Spotify.exe"`, selects ONLY Spotify's PID.
  - Given `[Discord.exe (Active), Game.exe (Active)]` and `smtc_app_id = "Spotify.exe"`, returns `None` (NEVER picks Discord or Game or falls back to system loopback!).
  - Given `ext_driving = true`, `smtc_app_id = ""`, sessions `[Discord.exe (Active), msedge.exe (Active)]`, selects `msedge.exe` (known browser) and ignores Discord.
- `test_atomic_vocal_energy_roundtrip_and_clamp`: verifies `store_vocal_energy` / `load_vocal_energy` clamp `NaN`/out-of-range values to `0.0..=1.0`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --manifest-path native/Cargo.toml audio_capture::tests`
Expected: FAIL (`audio_capture` not yet implemented).

- [ ] **Step 3: Implement `native/src/audio_capture.rs`**

Key implementation details pinned by spec Section 6.1 & Windows WASAPI invariants:
- `is_process_loopback_supported_os()`: query Windows build via `RtlGetVersion` (dynamically from `ntdll.dll` or `GetVersionExW`? Use `ntdll!RtlGetVersion` so it is immune to app manifest version lying — checks `dwMajorVersion > 10 || (dwMajorVersion == 10 && dwBuildNumber >= 19041)`).
- **COM Activation (`activate_process_loopback_client(pid: u32)`):**
  - Thread initializes COM with `COINIT_MULTITHREADED` + RAII `CoUninitialize` drop guard.
  - Implement completion handler using `#[windows::core::implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]` signaling an OS event/channel (bounded timeout `1500ms`).
  - Construct `AUDIOCLIENT_ACTIVATION_PARAMS` (`ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`, `ProcessLoopbackParams: { TargetProcessId: pid, ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE }`), wrap pointer in `ManuallyDrop<PROPVARIANT>` with `VT_BLOB` (`cbSize`, `pBlobData`) so `Drop` never frees stack memory!
  - Call `ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*propvar), &handler)`.
  - Initialize `IAudioClient` in `AUDCLNT_SHAREMODE_SHARED` with `AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY`, requesting 2-channel `IEEE_FLOAT` 48 kHz (`WAVEFORMATEXTENSIBLE` / `WAVEFORMATEX`), buffer duration 20ms–40ms (`200_000`–`400_000` 100ns units), attach Win32 `CreateEventW` via `SetEventHandle`, get `IAudioCaptureClient`, call `Start()`.
- **Target PID Resolution (`resolve_target_process_pid`):**
  - Enumerate sessions via `IMMDeviceEnumerator::GetDefaultAudioEndpoint(eRender, eConsole)` → `IAudioSessionManager2::GetSessionEnumerator()`.
  - Inspect `IAudioSessionControl2::GetProcessId()` + `GetState()` (`AudioSessionStateActive` preferred; `Inactive` allowed only on exact `smtc_app_id` match).
  - Resolve image basename (`QueryFullProcessImageNameW`) and optional UWP AUMID (`GetApplicationUserModelId`).
  - For Chromium browsers (`chrome.exe`, `msedge.exe`, `brave.exe`, `opera.exe`, `vivaldi.exe`), ascend via `CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)` to the topmost process of the same executable name so `INCLUDE_TARGET_PROCESS_TREE` captures the audio service subprocess cleanly.
  - If no match found: return `None` → emit `AudioCaptureState::StandbyNoTarget`, park with a `5000ms` retry wait only while a session is active (`0% CPU` waiting on control event!).
- **Event-Driven Capture Loop (`fl-audio`):**
  - Wait with `WaitForMultipleObjects` on `[control_event, capture_event]` — zero polling!
  - Track `active_offset_sec` locally inside the active session (initialized from `session.initial_offset_sec` and updated immediately whenever `LiveDspAligner` emits a `DspLockUpdate`), so `VocalPauseGate` always evaluates `mapped_lyric_t = media_t * playback_rate_lyric + active_offset_sec` without a UI roundtrip.
  - Drain `IAudioCaptureClient::GetNextPacketSize` / `GetBuffer` (treating `AUDCLNT_BUFFERFLAGS_SILENT` as zero samples without reading buffer memory), advance `VocalFrontEnd`, run `LiveDspAligner` + `VocalPauseGate` (synced) or `PlainVocalPacer` (plain), update `shared_vocal_energy` (`AtomicU32`) lock-free, and send `DspSyncEvent` via `WakeSender` ONLY on actual state/lock/gate/plain-pos transitions (throttle `PlainPos` updates to ~10 Hz so `WM_WAKE_EVENT` stays ultra-light).
  - On `AUDCLNT_E_DEVICE_INVALIDATED` or process exit or `StopCapture` or `Resume`: call `Stop()`, drop all COM handles immediately, zero `shared_vocal_energy`.

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --manifest-path native/Cargo.toml audio_capture::tests; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: PASS, 0 warnings.

- [ ] **Step 5: Commit**

```powershell
git add native/Cargo.toml native/src/audio_capture.rs native/src/main.rs
git commit -m "feat(audio): add Windows WASAPI Process-Tree Loopback capture engine"
```

---

### Task 6: Kinetic Voice Reactivity (`native/src/renderer/mod.rs`, `native/src/renderer/kinetic.rs`)

**Files:**
- Modify: `native/src/renderer/mod.rs:62-84` (`RenderSnapshot`), `native/src/renderer/mod.rs` (where `kinetic.render` is called)
- Modify: `native/src/renderer/kinetic.rs` (orb glow & active word bloom rendering)
- Modify: `native/src/state/mod.rs:2040-2062` (pass `vocal_energy: 0.0` placeholder until Task 7 wires live atomic, keeping build green!)

**Interfaces:**
- Produces in `crate::renderer`:
  - `RenderSnapshot.vocal_energy: f32` (clamped `0.0..=1.0`, `0.0` when DSP inactive or `!cfg.fx_enabled`)
  - Pure helper in `renderer::kinetic`:
    - `pub(crate) fn apply_vocal_energy_modulation(base_orb_scale: f32, base_word_scale: f32, vocal_energy: f32, fx_enabled: bool) -> (f32, f32)` returning `(base_orb_scale * (1.0 + 0.22 * e), base_word_scale * (1.0 + 0.07 * e))` where `e = if fx_enabled { vocal_energy.clamp(0.0, 1.0) } else { 0.0 }`.

- [ ] **Step 1: Write failing tests in `native/src/renderer/kinetic.rs`**

Add unit test `test_vocal_energy_modulation_respects_fx_flag_and_bounds`:
- `fx_enabled == false`, `vocal_energy == 1.0` → returns `(base_orb_scale, base_word_scale)` unchanged.
- `fx_enabled == true`, `vocal_energy == 1.0` → orb scale `* 1.22`, word scale `* 1.07`.
- `fx_enabled == true`, `vocal_energy == f32::NAN` or `5.0` → safely clamped (`0.0` or `1.0`).

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --manifest-path native/Cargo.toml test_vocal_energy_modulation`
Expected: FAIL (`apply_vocal_energy_modulation` not defined).

- [ ] **Step 3: Wire `vocal_energy` into `RenderSnapshot` and `renderer/kinetic.rs`**

- Add `pub vocal_energy: f32` to `RenderSnapshot` in `native/src/renderer/mod.rs` and pass `vocal_energy: 0.0` in `state/mod.rs` (and any existing `RenderSnapshot` test fixtures).
- Implement `apply_vocal_energy_modulation` in `native/src/renderer/kinetic.rs` and apply it strictly at draw time to the aurora orb glow radius/alpha and active word draw scale — do **NOT** modify `ActiveWordPos::reserve_scale`, collision AABB solver `resolve_overlaps_2d`, or idle `needs_more` checks (so paused frames still terminate immediately at `0% CPU`).

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --manifest-path native/Cargo.toml renderer::; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: PASS.

- [ ] **Step 5: Commit**

```powershell
git add native/src/renderer/mod.rs native/src/renderer/kinetic.rs native/src/state/mod.rs
git commit -m "feat(renderer): add subtle Kinetic orb and bloom modulation from live vocal_energy"
```

---

### Task 7: `AppState` Orchestration, CC Grace Window, Visibility Zero-CPU & Smooth Offset Easing

**Files:**
- Modify: `native/src/main.rs` (spawn `AudioCaptureController` + `dsp_rx` channel, initialize new `AppState` fields)
- Modify: `native/src/window.rs` (`WM_POWERBROADCAST` → `app.audio_ctrl.notify_resume()`; `WM_DESTROY` → `app.audio_ctrl.shutdown()`; add `TIMER_DSP_CC_GRACE = 5` and `WindowAction::SetDspGraceTimer(bool)`)
- Modify: `native/src/state/mod.rs` (new DSP state fields, `should_run_audio_dsp`, `refresh_audio_dsp_state`, `set_auto_sync_with_audio`, `set_auto_sync_with_cc`, `reset_audio_dsp_session`, smooth offset easing in `effective_lyric_time`, Pause Gate / Plain Pacer application, `sync_status_badge` formatting, visibility/fullscreen shutdown hooks, live `vocal_energy` in `RenderSnapshot`)
- Modify: `native/src/state/events.rs` (drain `dsp_rx` without waking `VsyncPacer` when hidden/paused, sync clock/seek to `audio_ctrl`, trigger `refresh_audio_dsp_state` on track/play/pause/CC transitions)

**Interfaces:**
- Consumes: `AudioCaptureController`, `DspSyncEvent`, `DspTrackSession`, `AudioCaptureState`, `AutoSyncSource`, `DspLockKind`, `PauseGateEvent`, `load_vocal_energy`
- Produces on `AppState` (consumed by Task 8 UI/Menu/Bridge):
  - `pub(crate) fn should_run_audio_dsp(&self, now: Instant) -> DspRunDecision` (`Run { role_plain: bool, start_in_mid_mode: bool } | DeferForCcGrace | Stop`)
  - `pub fn refresh_audio_dsp_state(&mut self) -> Vec<WindowAction>`
  - `pub fn set_auto_sync_with_audio(&mut self, enabled: bool) -> Vec<WindowAction>` (provenance-safe: resets only `AudioDsp` map, never clobbers `YoutubeCc`)
  - `pub fn set_auto_sync_with_cc(&mut self, enabled: bool) -> Vec<WindowAction>` (provenance-safe: resets only `YoutubeCc`/legacy map, never clobbers `AudioDsp`)
  - `pub fn reset_audio_dsp_session(&mut self)` (clears session-only Pause Gate anchors, plain pos, visual easing bias)
  - `pub fn audio_dsp_diag_summary(&self) -> String` (sanitized single-line status for `build_diagnostics`)

- [ ] **Step 1: Write failing unit tests in `native/src/state/mod.rs`**

Test pure arbitration & provenance helpers (covering Review Focus #4 and Spec Section 6.2):
- `test_should_run_audio_dsp_stops_when_paused_hidden_fullscreen_or_manual`:
  - Verifies `Stop` when `!auto_sync_with_audio`, `!is_playing`, `!visible`, `fullscreen_hidden`, `showcase_active`, `is_live_wall_mode`, `has_manual_override`, or `current_time_map.is_user_customized()`.
- `test_should_run_audio_dsp_yields_to_yt_cc_and_defers_during_2500ms_grace`:
  - On YouTube (`ext_driving == true`, `auto_sync_with_cc == true`, `cc_fetch_state == ""`), at `t + 1.0s` returns `DeferForCcGrace`; at `t + 2.6s` (or once `cc_fetch_state == "none"` / `"pot_gated"`) returns `Run`.
  - When `current_time_map.effective_auto_sync_source() == AutoSyncSource::YoutubeCc`, returns `Stop` (Role 1 yields to YT CC on Play #1 and Play #2!).
  - When `current_time_map.effective_auto_sync_source() == AutoSyncSource::AudioDsp`, returns `Run { start_in_mid_mode: true, .. }`.
- `test_toggling_cc_and_audio_sync_never_clobber_each_other`:
  - Pure provenance helper verifying turning `auto_sync_with_cc` OFF leaves an `AudioDsp` `LyricTimeMap` intact, and turning `auto_sync_with_audio` OFF resets an `AudioDsp` map to identity while leaving a `YoutubeCc` map intact.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --manifest-path native/Cargo.toml test_should_run_audio_dsp`
Expected: FAIL (`should_run_audio_dsp` not defined).

- [ ] **Step 3: Implement `AppState`, `main.rs`, and `window.rs` integration**

Pin exact spec behaviors:
- **Grace window (`2.5s`):** Track `dsp_cc_grace_started_at: Option<Instant>` on new YouTube track load (`ext_driving && cfg.auto_sync_with_cc && cc_fetch_state.is_empty()`), arming `TIMER_DSP_CC_GRACE` (`2500 ms` one-shot Win32 timer via `WindowAction::SetDspGraceTimer(true)`) so `AppState` wakes cleanly once grace expires without busy polling.
- **Smooth offset easing (`<= 1.2s`):** Store `dsp_visual_offset_bias_sec: f64` decaying smoothly to `0.0` over `0.6s` whenever `|Δoffset| <= 1.2s` so Kinetic words never visually jump backward; snap immediately when `|Δoffset| > 1.2s`.
- **Session-only Pause Gate & Plain Pacing:**
  - Keep `dsp_session_time_map: Option<LyricTimeMap>` (holds session-only paired DJ-drop anchors via `add_session_drop_anchor_pair`; NEVER written to `native_config.json`) alongside `current_time_map` (persisted only on correlation-verified `IntroLock` / `MidRefinement` with `AutoSyncSource::AudioDsp`).
  - In `effective_lyric_time()`: if active candidate is plain and `dsp_plain_pos.is_some()`, return `dsp_plain_pos`; else if `dsp_pause_hold_sec.is_some()`, clamp `effective_time` smoothly to `dsp_pause_hold_sec`; else use `dsp_session_time_map.as_ref().unwrap_or(&self.current_time_map).media_to_lyric(media_t) + dsp_visual_offset_bias_sec`.
- **Status badge copy (exact from spec Section 6.6):**
  - Only populate `sync_status_badge` when no higher-priority YT CC / manual badge owns it:
    - Listening: `"🎧 DSP: đang lắng nghe..."`
    - Intro/Mid locked: `format!("🎧 DSP: khóa {}{:.2}s", sign, offset_sec)` or `"🎧 DSP: chuẩn nhịp"` (`|offset| <= 0.14s`)
    - Plain pacing active: `"🎧 DSP: hãm nhịp lời thuần"`
    - Standby no target (only when DSP is actually needed & no YT CC): `"🎧 DSP: chờ tách tiến trình phát"`
- **RenderSnapshot:** Pass `load_vocal_energy(&self.shared_vocal_energy)` (forced to `0.0` when `!self.cfg.fx_enabled` or capture idle).
- **Visibility / Fullscreen hooks:** Call `refresh_audio_dsp_state()` whenever `visible` or `fullscreen_hidden` changes (including inside `poll_idle_state` and fullscreen check in `tick_and_render`), immediately stopping capture at `0% CPU`.

- [ ] **Step 4: Run full Rust test suite and clippy**

Run: `cargo test --manifest-path native/Cargo.toml; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: PASS (all existing 128+ tests + all new Task 1–7 tests green, 0 warnings).

- [ ] **Step 5: Commit**

```powershell
git add native/src/main.rs native/src/window.rs native/src/state/mod.rs native/src/state/events.rs
git commit -m "feat(state): integrate Audio DSP capture lifecycle, CC grace window, visibility stop, and smooth easing"
```

---

### Task 8: Tray Menu, HTTP Bridge, Remote Actions & Extension Popup Controls + Milestone 1 Verification

**Files:**
- Modify: `native/src/menu.rs:70-80`, `native/src/menu.rs:385-410`
- Modify: `native/src/bridge_http.rs:270-285`, `native/src/bridge_http.rs:325-345`
- Modify: `native/src/state/mod.rs:24-45` (import `CMD_TOGGLE_AUTO_SYNC_AUDIO`)
- Modify: `native/src/state/menu_actions.rs:10-22`, `native/src/state/menu_actions.rs:135-175` (handle `CMD_TOGGLE_AUTO_SYNC_AUDIO`, route `CMD_TOGGLE_AUTO_SYNC_CC` through `set_auto_sync_with_cc`, call `refresh_audio_dsp_state()` on `CMD_TOGGLE_VISIBLE`, call `reset_audio_dsp_session()` on `CMD_REMIX_CLEAR_ANCHORS`)
- Modify: `native/src/state/remote.rs:80-120`, `native/src/state/remote.rs:260-280`, `native/src/state/remote.rs:568-590` (expose `auto_sync_with_audio`, route `auto_sync_with_audio` & `auto_sync_with_cc` patches through provenance-safe helpers, append `audio_dsp_diag_summary()` in `build_diagnostics`, refresh DSP on remote visibility toggle)
- Modify: `youtube-extension/popup.html:595-610`
- Modify: `youtube-extension/popup.js:305-315`, `youtube-extension/popup.js:908-918`, `youtube-extension/popup.js:1762-1770`

**Interfaces:**
- Consumes from Task 7: `AppState::set_auto_sync_with_audio`, `set_auto_sync_with_cc`, `refresh_audio_dsp_state`, `reset_audio_dsp_session`, `audio_dsp_diag_summary`
- Produces:
  - `menu::CMD_TOGGLE_AUTO_SYNC_AUDIO: usize = 1096`
  - JSON fields (camelCase): `AppRemoteState.autoSyncWithAudio: bool`, `RemoteControlPatch.autoSyncWithAudio?: bool`
  - DOM control: `#chkAutoSyncAudio` checkbox bound to `autoSyncWithAudio`

- [ ] **Step 1: Write failing test in `native/src/bridge_http.rs`**

Add unit test `test_remote_control_patch_deserializes_auto_sync_with_audio`:
- Deserialize `{"autoSyncWithAudio": false}` into `RemoteControlPatch` and assert `patch.auto_sync_with_audio == Some(false)`.
- Deserialize `{}` and assert `patch.auto_sync_with_audio == None`.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --manifest-path native/Cargo.toml test_remote_control_patch_deserializes_auto_sync_with_audio`
Expected: FAIL (`auto_sync_with_audio` field missing).

- [ ] **Step 3: Wire Tray Menu, HTTP Bridge, Remote/Menu Actions, Diagnostics, and Extension Popup**

- In `native/src/menu.rs`:
  - Add `pub const CMD_TOGGLE_AUTO_SYNC_AUDIO: usize = 1096;`
  - Inside `"Đồng bộ && Remix bài này"`, directly below `CMD_TOGGLE_AUTO_SYNC_CC`, append checked/unchecked menu item `w!("Tự đồng bộ nhịp bằng giọng hát (Audio DSP)")`.
- In `native/src/state/mod.rs` & `native/src/state/menu_actions.rs`:
  - Import `CMD_TOGGLE_AUTO_SYNC_AUDIO`; route `CMD_TOGGLE_AUTO_SYNC_AUDIO` → `self.set_auto_sync_with_audio(!self.cfg.auto_sync_with_audio)` (plus toast), route `CMD_TOGGLE_AUTO_SYNC_CC` → `self.set_auto_sync_with_cc(!self.cfg.auto_sync_with_cc)`, call `actions.extend(self.refresh_audio_dsp_state())` on `CMD_TOGGLE_VISIBLE`, and call `self.reset_audio_dsp_session()` on `CMD_REMIX_CLEAR_ANCHORS`.
- In `native/src/bridge_http.rs` & `native/src/state/remote.rs`:
  - Add `pub auto_sync_with_audio: bool` to `AppRemoteState` and `pub auto_sync_with_audio: Option<bool>` to `RemoteControlPatch`.
  - Populate `auto_sync_with_audio: self.cfg.auto_sync_with_audio` in `build_remote_state`, handle `patch.auto_sync_with_audio` and `patch.auto_sync_with_cc` via `set_auto_sync_with_audio` / `set_auto_sync_with_cc`, refresh DSP when `patch.visible` changes, and include `Audio DSP: {}` (`self.audio_dsp_diag_summary()`) in `build_diagnostics`.
- In `youtube-extension/popup.html`:
  - Directly below the `#chkAutoSyncCc` `.toggle-row`, add:
    ```html
    <label class="toggle-row">
      <span class="toggle-label">Tự căn nhịp bằng giọng hát (Audio DSP)</span>
      <span class="switch"><input id="chkAutoSyncAudio" type="checkbox" checked /><span class="switch-track"></span></span>
    </label>
    ```
- In `youtube-extension/popup.js`:
  - Query `const chkAutoSyncAudio = document.getElementById('chkAutoSyncAudio');`
  - Sync checked state `chkAutoSyncAudio.checked = st.autoSyncWithAudio !== false;`
  - Register `[chkAutoSyncAudio, 'autoSyncWithAudio']` right after `[chkAutoSyncCc, 'autoSyncWithCc']` in the toggle listener table.

- [ ] **Step 4: Run complete automated verification + release size check**

Run:
```powershell
cargo test --manifest-path native/Cargo.toml
cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings
cargo build --release --manifest-path native/Cargo.toml
(Get-Item native\target\release\float-lyric.exe).Length / 1MB
```
Expected:
- All tests PASS.
- `clippy` PASS with 0 warnings.
- `float-lyric.exe` builds cleanly and size stays `<= 2.8 MB` (within `+300 KB` budget over `~2.42 MB`).

- [ ] **Step 5: Commit**

```powershell
git add native/src/menu.rs native/src/bridge_http.rs native/src/state/mod.rs native/src/state/menu_actions.rs native/src/state/remote.rs youtube-extension/popup.html youtube-extension/popup.js
git commit -m "feat(ui): expose Audio DSP sync toggle in Tray Menu, HTTP Bridge, and Extension Popup"
```

---

## Milestone 1 Real-World Verification Gate (Before Planning Milestone 2)

After Task 8 passes automated checks, run this quick manual verification on Windows to validate & tune `VocalFrontEnd` $V(t)$ thresholds before planning Milestone 2 (`SyllableWordLearner` + `dsp_word_cache`):

1. **Spotify / local player (no YT CC) across 4 genres** (Vietnamese Ballad, V-Pop, English Pop, EDM/Vinahouse): confirm `sync_status_badge` transitions `🎧 DSP: đang lắng nghe...` → `🎧 DSP: khóa ...` / `🎧 DSP: chuẩn nhịp`, and Kinetic orb responds subtly to vocals.
2. **Isolation test:** Join a Discord voice call or play a game simultaneously with Spotify — confirm zero cross-talk into `vocal_energy` or false offset jumps.
3. **Mute test:** Mute Spotify / YouTube tab mid-song for 10s then unmute — confirm lyrics do NOT freeze or shift.
4. **Zero-CPU test:** Pause music, press `Ctrl+Alt+H` to hide overlay, and open a fullscreen game/video — confirm `float-lyric.exe` drops to `0.0% CPU` in Task Manager.
5. **YouTube with CC test:** Open a YouTube MV that has working CC — confirm Audio DSP defers cleanly during the 2.5s grace window and yields without badge flicker.
