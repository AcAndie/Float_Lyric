# Project 2: Tier 1 Pure-DSP Prosody Engine (0 MB) — Design Specification (Rev 3)

**Date:** 2026-12-31  
**Status:** Approved (Rev 3 — Incorporates Pre-Implementation Audit + OSS/Industry Refinements)  
**Project:** Float Lyric (`native/` + `youtube-extension/`)

---

## 1. Roadmap Context

This specification is **Project 2 of 3** in the agreed Float Lyric roadmap:

1. **Project 1 (Completed — `9a08499` + post-audit fixes, 169 unit tests):** Scope Trim (Level 2) & Core State Decomposition — removed TTS Reader, AI/Vision/DPAPI, hand-rolled self-updater; slimmed Tray Menu; decomposed `AppState` into 5 sub-structs (`DspSessionState`) with airtight reset invariants; split `process_incoming_events`; added extension verification to CI.
2. **Project 2 (This spec) — Tier 1 Pure-DSP Prosody Engine (0 MB):** Extend WASAPI process-tree loopback and the existing pure-Rust 50 Hz DSP frontend to extract real-time vocal prosody (robust loudness stress relative to speaker baseline, speaker-adaptive F0 pitch contour, low-latency voice presence/pause state, and adaptive syllable onset pulse) for **both speeches/YouTube CC and music**, driving subtle, readability-first visual rhythm and emphasis across all 3 display modes (`KineticBurst`, `KaraokeLine`, `SoftScroll`).
3. **Project 3 (Future spec) — Tier 2 Optional Local Constrained Phonetic Aligner (~35–65 MB offline):** Opt-in lightweight local multilingual acoustic encoder + constrained Viterbi/DP word aligner against existing YouTube CC / scraped lyrics.

---

## 2. Intent & Why

Float Lyric's core value is displaying accurate lyrics and speech captions in a compact corner overlay that feels alive with the speaker's or singer's natural delivery.

Today, two structural gaps make spoken videos (speeches, talks, podcasts, interviews on YouTube CC) and many songs feel visually flat:
1. **WASAPI audio capture is completely disabled on YouTube CC speeches, live DOM CC, manual `.lrc` overrides, user-customized Remix maps, and songs with native word-level formats or completed DSP word cache** (`evaluate_audio_dsp_decision` in `native/src/state/mod.rs`). Speeches receive zero live audio telemetry.
2. **Even when WASAPI is running on music**, `VocalFrontEnd` (`native/src/dsp_sync.rs`) already computes 50 Hz FFT, loudness, SuperFlux onset, and YIN pitch periodicity (`85–900 Hz`), but **discards the detected F0 pitch**, forwards only a single scalar `vocal_energy: f32` via `AtomicU32`, and only applies a tiny scale nudge in `KineticBurst` while `KaraokeLine` and `SoftScroll` ignore live audio completely. Meanwhile, `LyricWordBubble.emphasis` is statically guessed from punctuation/text length at parse time, which is flat on unpunctuated YouTube Auto-ASR captions.

Project 2 closes both gaps with **0 MB of external models** and **zero new crate dependencies**, delivering **subtle, readability-first (Mức 1 — Tinh tế)** vocal rhythm and emphasis across all 3 modes without interfering with caption timing.

---

## 3. Goals, Non-Goals & Anti-Goals

### Goals
1. **Live Prosody Extraction (Pure Rust, 0 MB, 50 Hz):** Extract 4 normalized real-time prosody features per 20 ms hop in a new Win32-free, deterministically testable module `native/src/prosody.rs`:
   - `speech_energy` (`0.0..=1.0`): low-latency single-stage smoothed voice presence/loudness computed directly from raw vocal activity + `vocal_rms` (relaxes cleanly toward `0.0` within ~150–200 ms on speaker micro-pauses, avoiding stacked multi-layer lag).
   - `stress` (`0.0..=1.0`): robust per-speaker adaptive vocal emphasis combining positive loudness excursion above a rolling 6-second median/MAD speaker baseline (preventing sustained dramatic phrases from self-canceling and preventing wide-variance raw speeches from flattening out) and low-floor adaptive SuperFlux syllable attack surge (working equally well on quiet `-28 dBFS` podcasts and loud `-10 dBFS` music).
   - `pitch_rel` (`-1.0..=1.0`): semitone deviation from the speaker's rolling voiced F0 median (`±6.0` semitones clamped) with single-frame octave-glitch rejection, a **3-point median pre-filter** (eliminating 1-frame creaky-voice / glottal-fry 3–6 st spikes at only 20 ms cost), AND automatic fast re-centering when a sustained register shift detects a speaker change (e.g., 2-person male/female podcast interview).
   - `onset_pulse` (`0.0..=1.0`): fast-attack, smooth-decay (~140 ms) syllable onset pulse above an adaptive low-floor SuperFlux baseline (`floor >= 0.008`), active even on crisp consonant-initial syllables before `smoothed_prob` ramps up.
2. **Sub-Sample YIN F0 & Mono Fast-Path Inside Existing `VocalFrontEnd`:**
   - Extend `VocalFrontEnd` in `native/src/dsp_sync.rs` to return `(harmonicity, Option<f32>)` with YIN first-dip selection + 3-point parabolic interpolation.
   - Use a speech-friendly **75 Hz HPF** and **0.45 stereo side-subtraction** when `speech_mode == true` (preventing octave-up F0 errors on deep male 85–130 Hz voices and preserving off-center podcast speakers), while keeping **150 Hz HPF** and **0.85 side-subtraction** when `speech_mode == false` for 100% bit-for-bit parity on existing music sync/word-learner tests.
   - Evaluate `mono_bypass` **before** running `fft_in_place(&mut self.fft_side)` so mono speeches/podcasts skip the side-channel 2048-pt FFT completely (~40% DSP CPU savings on mono audio).
3. **Speech-Friendly Process Loopback Mode (`DspSessionMode::ProsodyOnly`):** Enable WASAPI process-tree loopback in a lightweight `ProsodyOnly { is_speech: bool }` mode (skipping `LiveDspAligner`, `VocalPauseGate`, `PlainVocalPacer`, `SyllableWordLearner`, and skipping `lines` cloning on `DspTrackSession`) whenever playback is active & visible and `auto_sync_with_audio && prosody_enabled` are both enabled — covering YouTube CC (timed & live DOM CC), manual `.lrc` overrides, user-customized maps, and completed-cache / native-word-level songs under YT CC. Also run `ProsodyTracker` inline during existing music sync/learn modes at zero extra capture cost.
4. **Lock-Free Zero-Allocation Telemetry (`AtomicU64`) + Render-Thread Smoothing:**
   - Replace `shared_vocal_energy: Arc<AtomicU32>` with `shared_prosody: Arc<AtomicU64>` packing all 4 prosody floats into 4× `u16` fixed-point values for single-instruction tear-free reads.
   - Zero `shared_prosody` immediately on `StartSession` (even when reusing the same browser capture handle) so stale prosody from the prior video never bleeds across transitions.
   - Smooth `ProsodySnapshot` via FPS-independent EMA ($\tau \approx 45\text{ ms}$) on `Direct2DRenderer` for `KaraokeLine` and `SoftScroll`, eliminating 50 Hz staircase stepping and sub-pixel text hinting shimmer on 120/144/165/240 Hz monitors.
5. **Subtle, Readability-First Visual Prosody Across All 3 Render Modes (User-Selected Mức 1):**
   - **Kinetic Burst (`renderer/kinetic.rs`):** Smoothly capture live `stress` (peak max) and `pitch_rel` (EMA) onto active `WordImpact` during the word's initial 0.22 s active window (disabled on delayed `is_live_wall_mode` Live DOM CC so ~1 s late captions never falsely bloom to unrelated current speech); fuse acoustic stress with **lexical salience** from existing `LyricWordBubble.emphasis` (`salience = 0.55..=1.0` so unstressed function/filler words like *"và" / "là" / "the" / "uh"* do not steal focus on loud breaths while content words keep 100% bloom); add **sustained hold glow** (`word_dur > 0.45s` gated by live `speech_energy`) so long-held singing notes/stressed words stay warmly lit mid-hold; apply **all** scale multipliers (`bloom_scale_mult` + `live_active_scale_mult`, combined cap `<= 1.56`) **before** `resolve_overlaps_2d` (and honor `scale.max(reserve_scale)` consistently) so strict zero-overlap and edge margins are mathematically guaranteed; weight vertical pitch inflection by `effective_stress` (`±1.4` DIPs max → `2 × 1.4 = 2.8 < 4.0` DIPs guaranteed vertical margin, preventing tonal-language syllable bounce on Vietnamese/Mandarin); gently ease upward flow velocity (`0.78x` floor, fast ~100 ms EMA) during true speaker pauses; pulse the orb subtly with `speech_energy` and `onset_pulse`.
   - **Karaoke (`renderer/karaoke.rs`):** Subtly brighten active-word glow alpha (`0.42..0.78`) and restrained spread (`1.3..1.65` DIPs, with `±2.2` DIP vertical clip padding so top/bottom glow never clips) on the currently-sung segment — enriched with **sustained hold glow** (`word_dur > 0.45s` × live `speech_energy`, disabled on whole-line fallback) so long-held vocal notes retain warm Apple Music / BetterLyrics-style trailing halo even when mid-note loudness flattens — and apply a silky render-smoothed whole-line vertical breath (`0..-1.4` DIPs) via a Direct2D translation transform across the entire active line (zero ghosting, zero mid-character tearing, zero `KaraokeHitCache` churn).
   - **Soft Scroll (`renderer/scroll.rs`):** Subtly breathe active center-line scale (`1.00..1.035x` with safe horizontal padding so long lines never clip), accent halo glow (`0.36..0.62`), and stress-weighted vertical inflection (`±1.4` DIPs, pushing bilingual translation `tr_y` safely downward when `y_offset > 0`) driven by render-smoothed prosody, tapering smoothly to `0` on neighboring lines.
6. **Clean Opt-Out Control, Clear Master-Switch UX & Backward Compatibility:** Add `prosody_enabled: bool` (default `true`) to `AppConfig`, `AppRemoteState`, `RemoteControlPatch`, and 1 toggle switch (`Nhịp điệu & nhấn nhá theo giọng nói`) in Popup Tab `Giao diện` that clearly disables with an explanatory subtext (*"Cần bật Audio DSP trong tab Cài đặt"*) whenever the master privacy switch `auto_sync_with_audio` is OFF.

### Non-Goals
- **No caption/lyric clock warping or micro-pause clock freezing on YouTube CC** (explicitly rejected by user selecting Approach A over Approach B; word/phoneme alignment belongs to Project 3).
- **No offline/ML model downloads, ONNX runtime, or new Rust crates** (`0 MB` footprint preserved).
- **No microphone capture or global system loopback fallback** (strict `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` on Windows 10 Build ≥ 19041 remains mandatory).
- **No new Win32 Tray Menu clutter** (Project 1 kept the Tray Menu slim; `prosody_enabled` lives in Popup Tab `Giao diện` + `native_config.json`).
- **No disk caching of prosody data** (prosody is live, instantaneous, and speaker-adaptive with 0-latency first-play operation).

### Known OS Trade-Off (Documented)
- **Browser Process-Tree Isolation Scope:** Windows `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` isolates the entire browser process tree (all tabs in that browser), not individual browser tabs. If a user watches a muted YouTube talk with CC ON while another tab in the same browser plays audio, `ProsodyOnly` receives the other tab's audio. Turning off `prosody_enabled` (or `auto_sync_with_audio`) stops it immediately.

### Anti-Goals (Unacceptable Failure Modes)
- **Visual jitter, 50 Hz staircase flicker, edge clipping, or word overlap:** Under Mức 1 (Tinh tế), text must NEVER jitter frame-to-frame on 120–240 Hz displays, clip window edges on long words/lines, or overlap neighboring words (`resolve_overlaps_2d` invariants and monotonic `word_motions.p` must remain 100% preserved).
- **Breaking 0% CPU when paused/hidden/fullscreen or when `auto_sync_with_audio == false`:** Turning off `auto_sync_with_audio` MUST guarantee zero WASAPI capture everywhere; pausing/hiding/fullscreen MUST stop capture and return `needs_more = false` once transitions settle.
- **Triggering false prosody on digital silence, muted player, wide stereo drums/applause, or ~1 s delayed Live DOM CC:** Silence must decay all 4 prosody channels cleanly to `0.0` within ~200 ms without corrupting speaker baselines; wide stereo percussion must not masquerade as vocal stress; delayed `is_live_wall_mode` words must not latch unrelated current speech stress.
- **Breaking existing DSP sync/word-learner behavior:** All existing `dsp_sync::tests::*`, `state::tests::*`, and `renderer::kinetic::tests::*` behavioral invariants must remain intact (with only the 2 legacy single-scalar `vocal_energy` API unit tests replaced by their `ProsodySnapshot` equivalents).

---

## 4. Constraints

- **Platform & Toolchain:** Windows 10 Build ≥ 19041 / Windows 11 (`stable-x86_64-pc-windows-msvc`), Rust edition 2021. On older Windows 10 builds without process-tree loopback, `audio_capture.rs` stays `StandbyUnsupportedOs` and `ProsodySnapshot::default()` renders identically to pre-Project-2 behavior.
- **Dependencies:** Zero new crates in `native/Cargo.toml`.
- **Performance Budget:** `ProsodyTracker` runs at 50 Hz in the existing `fl-audio` thread with zero per-hop heap allocations; mono audio skips the side-channel 2048-pt FFT; `ProsodyOnly` skips `lines` cloning; `AtomicU64` read on the render thread is lock-free and wait-free; Direct2D text layout cache (`TextLayoutCache`) and `KaraokeHitCache` are NEVER invalidated by prosody modulation.
- **Config Backward Compatibility:** Existing `native_config.json` files without `prosody_enabled` deserialize with `prosody_enabled: true` via `#[serde(default = "default_true")]`.
- **Verification Gates:**
  - `cargo test --manifest-path native/Cargo.toml` passes completely (all existing tests + new F0, end-to-end PCM→prosody, lifecycle, and renderer modulation tests).
  - `cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings` passes with 0 warnings.
  - `cargo build --release --manifest-path native/Cargo.toml` succeeds.
  - `node --check` passes on all 4 JS files in `youtube-extension/` + DOM ID / manifest / URL integrity checks pass.

---

## 5. Approaches Considered & Selected

| Approach | Summary | Trade-offs | Decision |
|---|---|---|---|
| **Approach A — Lock-Free Real-Time Prosody Telemetry + `ProsodyOnly` Mode (Selected)** | Extract sub-sample YIN F0 + robust loudness stress + low-floor onset + low-latency voice presence in 50 Hz `VocalFrontEnd` + `ProsodyTracker`, publish via single lock-free `AtomicU64`, smooth on render thread for static-line modes, add `DspSessionMode::ProsodyOnly` for speeches/CC/overrides/cached songs, apply subtle Mức 1 modulation across Kinetic/Karaoke/Scroll. | Zero clock stutter on video essays with background music, 0 MB, clean seam for Project 3. Does not warp CC timestamps during pauses. | **Selected by user** |
| **Approach B — Approach A + Micro-Pause Clock Elasticity on YouTube CC** | Add soft caption clock holding (~0.5–0.8s) during acoustic silences on non-music YouTube CC speeches. | Tighter pause sync on raw speech Auto-ASR, but risks lag/catch-up stutter on talks with background music, applause, or accurate manual CC. | Rejected by user |
| **Approach C — Retrospective Word-Level Acoustic Emphasis Scoring** | Score each word's acoustic stress after the word finishes in the DSP worker and mutate `LyricWordBubble.emphasis` / disk cache. | Arrives too late on single-watch speeches/talks; adds cache complexity without fixing live delivery feel. | Dropped |

---

## 6. Detailed Technical Design

### 6.1 `VocalFrontEnd` Extensions (`native/src/dsp_sync.rs`)

1. **Extend `VocalFrame`** (backward-compatible fields with `Default`):
   ```rust
   #[derive(Debug, Clone, Copy, Default)]
   pub struct VocalFrame {
       pub media_t: f64,
       pub is_audible_audio: bool,
       pub vocal_prob: f32,
       pub vocal_energy: f32,
       pub onset_flux: f32,
       /// Unsmoothed per-frame vocal probability (0..1) before 60/180ms EMA (prevents stacked lag in ProsodyTracker)
       pub raw_vocal_prob: f32,
       /// Linear RMS of the center-masked vocal band (300..3400 Hz)
       pub vocal_rms: f32,
       /// Fundamental frequency F0 in Hz (85..900 Hz) when YIN confidence indicates voiced speech/singing
       pub f0_hz: Option<f32>,
   }
   ```
2. **Mono Fast-Path FFT Skip:**
   - Compute `let mono_bypass = rms_side < 0.05 * rms_mid;` **before** running `fft_in_place(&mut self.fft_side)`.
   - Only run `fft_in_place(&mut self.fft_side)` when `!mono_bypass`; in the spectral loop, treat `s_pow = 0.0, s_mag = 0.0, w_center = 1.0` when `mono_bypass` is true (cuts ~40% FFT CPU on mono podcasts/talks).
3. **Speech-Friendly Stereo Mask & YIN HPF:**
   - Add `speech_mode: bool` to `VocalFrontEnd` with `VocalFrontEnd::new_with_mode(sample_rate: u32, speech_mode: bool)` (`VocalFrontEnd::new(sr)` calls `new_with_mode(sr, false)` for 100% existing music parity).
   - Stereo mask side subtraction: `side_coeff = if self.speech_mode { 0.45 } else { 0.85 }`.
   - YIN pre-filter HPF: `hp_cutoff_hz = if self.speech_mode { 75.0 } else { 150.0 }`. Lowering HPF to 75 Hz in `speech_mode` preserves deep male 85–130 Hz fundamentals even when 2nd/3rd formants are stronger than $F_0$, eliminating octave-up errors while keeping `speech_mode == false` bit-for-bit identical.
4. **Zero-Allocation Sub-Sample YIN F0 Extraction:**
   - Preallocate `yin_cmndf: Vec<f32>` (size `YIN_BUF_LEN / 2 + 2`) in `VocalFrontEnd`.
   - Replace `compute_vocal_harmonicity` with `compute_vocal_pitch_and_harmonicity(&mut self) -> (f32, Option<f32>)`:
     - Populate `yin_cmndf[tau]` for `1..=tau_max`, tracking `min_cmndf` and `best_tau` over `tau_min..=tau_max`.
     - Derive `harm = ((0.60 - min_cmndf) / 0.48).clamp(0.0, 1.0)`.
     - Select F0 period via standard YIN **first local minimum** below absolute threshold `0.25` (walking down until `yin_cmndf[tau + 1] >= yin_cmndf[tau]`), falling back to `best_tau` only if `min_cmndf < 0.35`.
     - When `tau > tau_min && tau < tau_max`, apply 3-point parabolic interpolation using `yin_cmndf[tau - 1]`, `yin_cmndf[tau]`, `yin_cmndf[tau + 1]` (clamping offset to `[-0.5, 0.5]`), compute `f0_hz = ds_sr / refined_tau`, and return `Some(f0_hz)` iff `(85.0..=900.0).contains(&f0_hz)`.

### 6.2 Pure-DSP Prosody Tracker & Lock-Free Transport (`native/src/prosody.rs`)

Create `native/src/prosody.rs` (declared `mod prosody;` in `native/src/main.rs`), 100% platform-independent and unit-testable:

```rust
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ProsodySnapshot {
    /// Smoothed 0.0..=1.0 live voice presence/loudness (relaxes cleanly to 0.0 during pauses/silence)
    pub speech_energy: f32,
    /// Adaptive 0.0..=1.0 vocal stress above the speaker's rolling 6s median/MAD loudness & onset baseline
    pub stress: f32,
    /// Signed -1.0..=1.0 semitone inflection relative to rolling speaker F0 median (±6 st)
    pub pitch_rel: f32,
    /// Fast-decay 0.0..=1.0 syllable attack impulse
    pub onset_pulse: f32,
}
```

#### Lock-Free Packing (`AtomicU64`)
- `pack_prosody(p: ProsodySnapshot) -> u64` / `unpack_prosody(bits: u64) -> ProsodySnapshot`
- `store_prosody(slot: &AtomicU64, p: ProsodySnapshot)` / `load_prosody(slot: &AtomicU64) -> ProsodySnapshot`
- Bit layout (4 × `u16`, little-endian shifts 0/16/32/48):
  - Explicit defensive rule: raw `0u64` unpacks directly to `ProsodySnapshot::default()`.
  - Bits `0..16`: `speech_energy` quantized `(clamp(0,1) * 65535.0).round() as u16`.
  - Bits `16..32`: `stress` quantized `(clamp(0,1) * 65535.0).round() as u16`.
  - Bits `32..48`: `pitch_rel` center-encoded `((clamp(-1,1) * 32767.0).round() as i32 + 32768) as u16` (so `0.0` encodes as `32768` and unpacks as exact `0.0`).
  - Bits `48..64`: `onset_pulse` quantized `(clamp(0,1) * 65535.0).round() as u16`.

#### `ProsodyTracker` Rolling Normalization Algorithm (50 Hz, 0 heap allocs per hop)
- **Fixed-size stack/struct buffers:**
  - `loudness_ring: [f32; 300]` (~6.0 s of active vocal log-dB `20 * log10(vocal_rms + 1e-6)` samples from frames where `is_audible_audio && active_prob >= 0.28`).
  - `pitch_ring: [f32; 150]` (~3–6 s of voiced semitone values `12.0 * (f0_hz / 100.0).log2()` from frames where `is_audible_audio && active_prob >= 0.32 && f0_hz.is_some()`).
  - `recent_shift_st: [f32; 12]`, `shift_len: usize`, `shift_sign: i8` (for 2-speaker podcast/register-change fast re-centering).
  - `pitch_med3_buf: [f32; 3]`, `pitch_med3_len: usize`, `pitch_med3_idx: usize` (3-point median pre-filter for creaky-voice / glottal-fry glitch suppression).
  - `onset_floor: f32` (initialized to `0.012`, slow adaptive EMA of `onset_flux` on active frames).
  - `last_valid_st: Option<f32>`, `pending_jump_st: Option<f32>` (single-frame octave-glitch guard).
  - Output registers: `speech_energy`, `stress`, `pitch_rel`, `onset_pulse`.
- **Per-hop update `pub fn update(&mut self, frame: VocalFrame) -> ProsodySnapshot`:**
  1. **Silence / mute guard (`!frame.is_audible_audio`):**
     - Do NOT push into `loudness_ring`, `pitch_ring`, or `onset_floor` (preserves speaker calibration across pauses/mutes!).
     - Reset `shift_len = 0`, `pending_jump_st = None`, `pitch_med3_len = 0` (so post-pause phrases start fresh without mixing stale pre-pause voiced frames).
     - Decay all 4 registers toward `0.0` (`speech_energy *= 0.68`, `stress *= 0.70`, `pitch_rel *= 0.80`, `onset_pulse *= 0.65`, snapping `< 0.005` to `0.0` — near-zero within ~140–180 ms).
  2. **Low-Latency Voice Presence (`speech_energy`, single-stage smoothing):**
     - Let `active_prob = frame.raw_vocal_prob.max(frame.vocal_prob).clamp(0.0, 1.0)`.
     - Compute `db = 20.0 * (frame.vocal_rms.max(0.0) + 1e-6).log10()`.
     - Derive instantaneous relative level `level_norm` from `db` against `(med_db - 14.0)..(med_db + 6.0)` once baseline exists (fallback `frame.vocal_energy` before 4 active frames).
     - `raw_presence = if frame.raw_vocal_prob < 0.22 { level_norm * 0.25 } else { (active_prob * (0.30 + 0.70 * level_norm)).clamp(0.0, 1.0) }`.
     - Single-stage asymmetric EMA: attack `0.45` (~35 ms), release `0.24` (~75 ms) — reacts fast enough for real 300–500 ms speech pauses!
  3. **Robust Adaptive Loudness Stress & Low-Floor Syllable Onset (`stress`, `onset_pulse`):**
     - **Onset (works on quiet `-28 dBFS` podcasts & crisp consonant attacks):**
       - When `frame.vocal_rms > 0.0015 && (active_prob >= 0.20 || frame.onset_flux > self.onset_floor * 1.5)`:
         - Update `onset_floor` slowly (`alpha = 0.04` upward, `0.08` downward, clamped `>= 0.008`).
         - `let floor = self.onset_floor.max(0.008);`
         - `onset_excess = ((frame.onset_flux - floor * 1.35) / (floor * 2.4)).clamp(0.0, 1.0)`.
       - Else `onset_excess = 0.0`.
     - **Robust Median/MAD Loudness Stress:**
       - When `active_prob >= 0.28 && frame.vocal_rms > 0.001`:
         - Push `db` into `loudness_ring`.
         - Once `loudness_filled >= 4`: compute exact median `med_db` and MAD (`median(|x - med_db|)`) on a stack-allocated `[f32; 300]` scratch copy; `spread = (1.4826 * mad).clamp(2.5, 5.0)` dB; startup ramp `ramp = (loudness_filled as f32 / 12.0).min(1.0)`.
         - `z_loud = ((db - med_db) / spread).clamp(0.0, 2.4) / 2.4 * ramp`.
         - `prob_gate = ((active_prob - 0.18) / 0.45).clamp(0.0, 1.0)`.
         - `raw_stress = (0.68 * z_loud + 0.32 * onset_excess) * prob_gate`.
       - Else `raw_stress = 0.0`.
     - Smooth `stress` with attack `0.45`, release `0.18`.
     - Update `onset_pulse`: `if onset_excess > self.onset_pulse { self.onset_pulse = onset_excess; } else { self.onset_pulse *= 0.78; }`.
  4. **Speaker-Adaptive Pitch Contour (`pitch_rel`):**
     - When `active_prob >= 0.32` and `let Some(f0) = frame.f0_hz`:
       - Convert `st = 12.0 * (f0 / 100.0).log2()`.
       - Single-frame octave glitch rejection: if `last_valid_st` exists and `(st - last).abs() > 10.0`, store in `pending_jump_st` and skip this frame unless previous frame also had `pending_jump_st` within `±2.5` st (2nd consecutive frame confirms!).
       - **3-point median pre-filter (creaky-voice / glottal-fry suppression):** push accepted `st` into `pitch_med3_buf`; once `pitch_med3_len >= 3`, compute `filtered_st = median3(a, b, c)` (else `filtered_st = st`). This eliminates single-frame 3–6 st glottal-fry glitches completely at only 1 hop (20 ms) latency.
       - Check speaker/register shift against current `med_st` (when `pitch_filled >= 8`): if `(filtered_st - med_st).abs() > 5.5` with consistent sign for `12` consecutive voiced frames (~240–260 ms), fast-reset `pitch_ring` to `recent_shift_st[..12]` AND seed `pitch_med3_buf = [filtered_st; 3]` (`pitch_med3_len = 3`) so a 2-person podcast speaker change re-centers immediately instead of pegging at `±1.0`!
       - Push `filtered_st` into `pitch_ring`; once `pitch_filled >= 8`, compute stack-sorted median `med_st`; `raw_pitch = ((filtered_st - med_st) / 6.0).clamp(-1.0, 1.0)`.
       - Smooth `pitch_rel` with calm EMA `alpha = 0.22` (~90 ms, preventing tonal-language syllable jitter on Vietnamese/Mandarin).
     - When unvoiced: gently relax `pitch_rel *= 0.90` toward `0.0`.
- **`reset(&mut self)`:** Clears rings, 3-point median buffer, shift tracker, baselines, and registers (called on track change and seek).

### 6.3 Capture Lifecycle & `DspSessionMode::ProsodyOnly` (`audio_capture.rs`, `state/mod.rs`, `state/types.rs`)

1. **`DspSessionMode` (`audio_capture.rs`):**
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq)]
   pub enum DspSessionMode {
       LiveAlignOnly,
       LiveAlignAndLearn,
       PlainPace,
       WordLearnOnly,
       ProsodyOnly { is_speech: bool },
   }
   ```
   - In `ActiveDspRuntime::new(session)`:
     - Construct `frontend = VocalFrontEnd::new_with_mode(CAPTURE_SAMPLE_RATE, matches!(session.mode, DspSessionMode::ProsodyOnly { is_speech: true }))` and `prosody = ProsodyTracker::new()`.
     - In `ProsodyOnly`, `aligner = None`, `plain_pacer = None`, `word_learner = None`.
   - In `ActiveDspRuntime::process_pcm_chunk`:
     - Update `self.prosody.update(frame)` for every `VocalFrame` and publish the latest `ProsodySnapshot` into `prosody_slot: &AtomicU64`.
     - If `ProsodyOnly`, return immediately before `process_vocal_frame`.
   - **Zero `prosody_slot` on every boundary:** `StartSession` (including `same_target == true` reuse!), `sync_clock` seek (`large_jump`), stale capture (`>= 300 ms`), `StopCapture`, `Resume`, `StandbyNoTarget`, `StandbyUnsupportedOs`, and `Shutdown` MUST store `ProsodySnapshot::default()` into `prosody_slot`.

2. **`evaluate_audio_dsp_decision` & `refresh_audio_dsp_state` (`state/mod.rs`):**
   - Add `pub prosody_enabled: bool` to `DspRunInput`.
   - Master gate (always `Stop`):
     - `!inp.auto_sync_with_audio || !inp.is_playing || inp.playback_stopped || !inp.visible || inp.fullscreen_hidden || inp.showcase_active || (!inp.has_lines && !inp.is_live_wall_mode)`
   - Existing sync/learn paths for online music lyrics (`inp.has_online_lyrics && !inp.ext_has_captions && !inp.is_live_wall_mode && inp.has_lines && !inp.has_manual_override && !inp.user_customized_map`):
     - Preserve `DeferForCcGrace` during 2.5 s YT CC startup window.
     - If `auto_sync_source == YoutubeCc`: return `WordLearnOnly` if `!is_plain && can_learn_words && !word_cache_complete`, ELSE if `prosody_enabled` return **`ProsodyOnly { is_speech: false }`**, ELSE `Stop`.
     - Otherwise return `PlainPace` / `LiveAlignAndLearn` / `LiveAlignOnly` as before (running `ProsodyTracker` inline).
   - All remaining active-text paths (YouTube CC `ext_has_captions`, Live DOM CC `is_live_wall_mode`, manual `.lrc` overrides `has_manual_override`, user-customized maps `user_customized_map`, or non-online tracks with lines):
     - If `inp.prosody_enabled`: return **`DspRunDecision::Run { mode: DspSessionMode::ProsodyOnly { is_speech }, start_in_mid_mode: false }`** where `is_speech = inp.ext_has_captions || inp.is_live_wall_mode`.
     - Else: return `DspRunDecision::Stop`.
   - **Zero wasted `lines` allocation in `ProsodyOnly`:** In `refresh_audio_dsp_state`, pass `lines: if matches!(mode, DspSessionMode::ProsodyOnly { .. }) { Vec::new() } else { self.track.lines.clone() }` to `DspTrackSession`.
   - **Session key stability in `ProsodyOnly`:** `format!("prosody|{}|{}|{}|{}|{}", self.track.sig, self.source.last_ext_video_id, is_speech, self.source.ext_driving, self.source.current_smtc_app_id)`.
   - **Status badge (`compute_dsp_status_badge`):** Pass `is_prosody_only: bool`. When `is_prosody_only == true`: return `Some("🎧 DSP: từng từ (cache)")` if `word_cache_complete && applied_word_timings`, return `Some(String::new())` ONLY if `current_badge.starts_with("🎧 DSP:")`, and return `None` otherwise (preserving `"🎯 Tự căn YT CC..."`, `"✓ Đồng thuận..."`, `"Lời thuần..."`, and empty speech badges cleanly!).
   - **Diagnostics (`audio_dsp_diag_summary`):** Include `prosody_enabled` and `active_session_mode` (`Option<DspSessionMode>` on `DspSessionState`, reset to `None` in `new()` and `reset_session()`).

### 6.4 Subtle, Readability-First Visual Prosody Across All 3 Modes (`native/src/renderer/`)

1. **`RenderSnapshot` & Render-Thread Smoothing (`native/src/renderer/mod.rs`):**
   - Replace `pub vocal_energy: f32` with `pub prosody: ProsodySnapshot` and `pub prosody_active: bool`.
   - In `AppState::tick_and_render`:
     ```rust
     let prosody_active = self.cfg.prosody_enabled
         && self.clock.is_playing
         && matches!(self.dsp.capture_state, AudioCaptureState::Listening { .. });
     let live_prosody = if prosody_active {
         load_prosody(&self.shared_prosody)
     } else {
         ProsodySnapshot::default()
     };
     ```
   - Add `smoothed_prosody: ProsodySnapshot` to `Direct2DRenderer` (initialized to default; reset on `clear_word_cache()` or when `!snap.prosody_active || !snap.is_playing`). Each frame in `render()`, update `smoothed_prosody` toward `snap.prosody` with FPS-independent `alpha = 1.0 - (-dt * 22.0).exp()` (~45 ms) and pass `smoothed_prosody` into `KaraokeLine` and `SoftScroll` (eliminating 50 Hz staircase quantization on 120–240 Hz monitors!).

2. **Kinetic Burst (`native/src/renderer/kinetic.rs`):**
   - Extend `WordImpact` with `latched_stress: f32` and `latched_pitch: f32`; add `pitch_y_offset: f32` and `latched_stress: f32` to `ActiveWordPos`; add `pause_flow_mult: f32` (default `1.0`, reset in `clear()` and `timeline_jumped`) to `KineticState`.
   - **Capture & Freeze Rule:**
     - **Delayed Live DOM CC guard:** When `snap.is_live_wall_mode == true`, initialize `latched_stress = 0.0, latched_pitch = 0.0` and skip latching (prevents ~1 s late DOM captions from blooming to unrelated live audio; orb halo and calm pause breathing still respond naturally!).
     - For normal timed lyrics & YouTube CC: on orb impact (`hit_age = 0.0`), initialize `latched_stress = snap.prosody.stress`, `latched_pitch = snap.prosody.pitch_rel`. While `active` and `hit_age < 0.22`: `latched_stress = latched_stress.max(snap.prosody.stress)` and `latched_pitch += (snap.prosody.pitch_rel - latched_pitch) * (dt * 12.0).min(1.0)`. Freeze afterward.
     - Skipped rapid-speech words (force-inserted when `w.id != self.last_active_id && !self.impact_triggered_for_active`) and post-seek words (`rel_t > 0.42`) initialize with `latched_stress = 0.0, latched_pitch = 0.0` (never stealing the next word's stress).
   - **Pure helper `compute_kinetic_prosody_word(latched_stress: f32, latched_pitch: f32, emphasis: f32, orb_energy: f32, live: ProsodySnapshot, is_active: bool, word_dur: f32, word_frac: f32) -> KineticWordProsody`:**
     - Leave `target_post_hit_scale` and `evaluate_orb_emphasis` 100% untouched.
     - **Lexical-salience × acoustic-stress fusion:** `salience = (0.55 + ((emphasis - 0.76) / 0.24).clamp(0.0, 1.0) * 0.45).clamp(0.55, 1.0)` (passing function words at `0.76..0.88` receive `0.55..0.78x` acoustic emphasis so loud breaths on *"và" / "là" / "the" / "uh"* never steal visual focus; content words with `emphasis >= 1.0` keep full `1.0x`); `effective_stress = latched_stress.clamp(0.0, 1.0) * salience`.
     - **Sustained hold glow (active timed words only; pass `word_dur = 0.0` in `is_live_wall_mode`):** `hold_glow = if is_active { ((word_dur - 0.45) / 0.85).clamp(0.0, 1.0) * ((word_frac - 0.15) / 0.35).clamp(0.0, 1.0) * live.speech_energy.clamp(0.0, 1.0) } else { 0.0 }` (strictly gated on live `speech_energy` so early silence dies cleanly).
     - `bloom_scale_mult = 1.0 + 0.14 * effective_stress * orb_energy.clamp(0.0, 1.0)`.
     - `live_active_scale_mult = if is_active { 1.0 + 0.03 * live.speech_energy.clamp(0.0, 1.0) + 0.02 * live.onset_pulse.clamp(0.0, 1.0) } else { 1.0 }` (max `1.05x`).
     - **Airtight Zero-Overlap Scale Application (BEFORE `resolve_overlaps_2d`):**
       - Apply `(bloom_scale_mult * live_active_scale_mult)` directly to `pos.scale` (capped `<= 1.56`) and apply `pos.scale.max(reserve_scale * (1.0 + 0.14 * effective_stress))` (capped `<= 1.56`) to `pos.reserve_scale` **BEFORE `resolve_overlaps_2d`**, and draw at exact `pos.scale` (ZERO draw-time scale expansion after overlap solving!).
       - In `resolve_overlaps_2d` Step 3, use `positions[i].scale` (which now IS the exact draw scale, already clamped to `fit_max_scale` in Step 1!).
     - **Stress-Weighted Calm Pitch Inflection (Vietnamese/Tonal-Friendly & Guaranteed Zero-Overlap):**
       - `pitch_y_offset = -latched_pitch.clamp(-1.0, 1.0) * (0.45 + 0.55 * effective_stress) * 1.4` DIPs (bounded `-1.4..=1.4` DIPs).
       - Worst-case opposing pair shifts vertically by at most `2 × 1.4 = 2.8` DIPs < `4.0` DIP minimum vertical gap (with `1.2` DIP margin to spare!), preserving strict zero-overlap AND strictly monotonic `word_motions.p`!
     - `glow_boost = if is_active { (effective_stress * 0.14 + live.onset_pulse * 0.06 + hold_glow * 0.10).clamp(0.0, 0.22) } else { (effective_stress * 0.06).clamp(0.0, 0.08) }` (total glow alpha capped `<= 0.85`).
   - **Orb halo modulation (when `cfg.fx_enabled`):**
     - `compute_kinetic_orb_radius(raw_halo_r: f32, prosody: ProsodySnapshot) -> f32`: `raw_halo_r * (1.0 + 0.14 * prosody.speech_energy + 0.12 * prosody.onset_pulse)` (max `1.26x`), plus `halo_op` boost `prosody.speech_energy * 0.10 + prosody.stress * 0.08`.
   - **Responsive Calm Pause Breathing:**
     - `compute_pause_flow_mult(prosody: ProsodySnapshot, prosody_active: bool) -> f32`: when `prosody_active && prosody.speech_energy < 0.18`, `0.78 + 0.22 * (prosody.speech_energy / 0.18)`; else `1.0`.
     - Smooth on `KineticState` via FPS-independent EMA `alpha = 1.0 - (-dt * 10.0).exp()` (~100 ms time constant, responsive to real 300–500 ms pauses) and multiply into `dt_flow`.

3. **Karaoke (`native/src/renderer/karaoke.rs`):**
   - Extend `KaraokeUtf16Cursor` with `pub active_word_dur: f32` (populated with `(w.end_time - w.start_time) as f32` ONLY when a real word bubble matches in `compute_karaoke_utf16_cursor`, and `0.0` on whole-line fallback so a 4 s line sweep never triggers sustained-note hold glow!).
   - Pure helper `compute_karaoke_prosody_style(prosody: ProsodySnapshot, active_word_dur: f32, active_word_frac: f32) -> KaraokeProsodyStyle` (fed with `smoothed_prosody`):
     - `hold_glow = ((active_word_dur - 0.45) / 0.85).clamp(0.0, 1.0) * ((active_word_frac - 0.15) / 0.35).clamp(0.0, 1.0) * prosody.speech_energy.clamp(0.0, 1.0)`.
     - `prefix_glow_alpha = (0.42 + 0.04 * prosody.speech_energy).clamp(0.42, 0.46)`.
     - `active_glow_alpha = (0.42 + 0.28 * prosody.stress + 0.08 * prosody.onset_pulse + 0.14 * hold_glow).clamp(0.42, 0.78)`.
     - `active_glow_spread = (1.3 + 0.25 * prosody.stress + 0.10 * prosody.onset_pulse + 0.15 * hold_glow).clamp(1.3, 1.65)` DIPs (restrained horizontal spread so clip boundary stays clean).
     - `line_y_offset = -(prosody.stress * 0.85 + prosody.pitch_rel.max(0.0) * 0.55 + hold_glow * 0.35).clamp(0.0, 1.4)` DIPs.
   - Expand vertical clip padding in `compute_partial_clip_rect` and prefix clip from `±1.0` to `±2.2` DIPs (keep horizontal clip exact to prevent prefix/partial seam overlap).
   - Apply `Matrix3x2` translation `(0.0, style.line_y_offset)` uniformly around the entire active line (shadow + unsung base + cached prefix + partial word), keeping `origin` constant for 100% `KaraokeHitCache` hits, and reset to `identity_matrix()` before drawing the sub-line.

4. **Soft Scroll (`native/src/renderer/scroll.rs`):**
   - Pure helper `compute_scroll_prosody_style(prosody: ProsodySnapshot, dist: f32) -> ScrollProsodyStyle` (fed with `smoothed_prosody`):
     - `focus = (1.0 - (dist / 0.35)).clamp(0.0, 1.0)`.
     - `scale_mult = 1.0 + focus * (0.025 * prosody.stress + 0.010 * prosody.onset_pulse)` (clamped `1.0..=1.035`).
     - `glow_alpha = 0.36 + focus * (0.20 * prosody.stress + 0.06 * prosody.speech_energy)` (clamped `0.36..=0.62`).
     - `y_offset = -focus * prosody.pitch_rel.clamp(-1.0, 1.0) * (0.45 + 0.55 * prosody.stress.clamp(0.0, 1.0)) * 1.4` DIPs (clamped `-1.4..=1.4`).
   - Reserve safe horizontal margin `max_w = (dip_w - 34.0).max(80.0)` so `1.035x` center-line expansion never clips `stage_clip` on long lines, and offset bilingual `tr_y` by `style.y_offset.max(0.0)` so downward inflection never crowds the translation row.

### 6.5 Config, Bridge & Extension Wiring

- **`native/src/config.rs`:** Add `#[serde(default = "default_true")] pub prosody_enabled: bool` to `AppConfig` (default `true`).
- **`native/src/bridge_http.rs`:** Add `pub prosody_enabled: bool` (`prosodyEnabled`) to `AppRemoteState` and `pub prosody_enabled: Option<bool>` (`prosodyEnabled`) to `RemoteControlPatch`.
- **`native/src/state/remote.rs`:** Emit `prosody_enabled` in `build_remote_state`; apply `patch.prosody_enabled` in `apply_remote_control` calling `actions.extend(self.refresh_audio_dsp_state())`.
- **`youtube-extension/popup.html` & `popup.js`:**
  - In Tab `Giao diện` (`#pageStyle`, Visual Element Toggles card), add 1 toggle row directly under `#chkAppFx`:
    - Checkbox ID: `chkAppProsody`, subtext ID: `chkAppProsodySub`.
    - Default subtext: `Tinh tế theo lực nhấn & cao độ từ Audio DSP`.
  - In `popup.js` `renderAppState`: sync `chkAppProsody.checked = st.prosodyEnabled !== false;`, disable `chkAppProsody.disabled = !audioEnabled;`, and switch `chkAppProsodySub.textContent` to `'Cần bật Audio DSP trong tab Cài đặt'` whenever `st.autoSyncWithAudio === false`.
- **`README.md`:** Document Pure-DSP Prosody accurately and clarify that `dsp_word_cache` makes repeat word-learning 0% CPU while lightweight `ProsodyOnly` runs when prosody reactivity is enabled.

---

## 7. Testing & Verification Strategy

1. **YIN F0, Male Harmonic-Dominant Speech & Mono Fast-Path (`native/src/dsp_sync.rs`):**
   - Harmonic-dominant deep male tones (100 Hz, 120 Hz where 2nd/3rd harmonics are stronger than $F_0$), female (220 Hz), and singing (440 Hz) recover `f0_hz` within `±3%` with zero octave-up errors; broadband noise returns `None`.
   - `speech_mode = true` preserves off-center stereo speaker RMS; mono fast-path skips side FFT while keeping `test_vocal_frontend_mono_track_bypass` passing.
2. **Prosody Normalization, End-to-End PCM→Prosody, Speaker Change & Packing (`native/src/prosody.rs`):**
   - `pack_prosody` / `unpack_prosody` round-trip (`< 1e-4`), exact `0.0` on `pitch_rel`, raw `0u64` safety, NaN/Inf clamping.
   - **End-to-end `PCM -> VocalFrontEnd(speech_mode=true) -> ProsodyTracker`** at BOTH quiet `-28 dBFS` and loud `-10 dBFS` speech with `+6 dB` stressed bursts produces non-zero `onset_pulse > 0.30` and comparable `stress > 0.50`!
   - Robust baseline: wide-variance speech (`MAD ~ 4 dB`) and sustained 1.5 s loud phrase keep high `stress` without self-canceling.
   - Pitch inflection, single-frame octave-glitch rejection, **single-frame 3–6 st creaky-voice / glottal-fry glitch rejection via 3-point median pre-filter**, AND 2-speaker male (115 Hz) → female (230 Hz) podcast transition re-centering within ~300 ms.
   - Silence/mute safety: `!is_audible_audio` decays all 4 channels `< 0.02` within 10 frames without dragging down speaker baselines (and clears the 3-point pitch median buffer cleanly).
3. **Capture Lifecycle & Decision Matrix (`native/src/state/mod.rs`):**
   - `ProsodyOnly { is_speech: true }` on YouTube CC & Live DOM CC; `ProsodyOnly { is_speech: false }` on manual `.lrc`, user-customized maps, and completed-cache / native-word-level songs under YT CC.
   - Master privacy switch `auto_sync_with_audio == false` always returns `Stop`; `prosody_enabled == false` stops `ProsodyOnly` while preserving online music alignment.
   - `compute_dsp_status_badge` preserves `🎯 Tự căn YT CC...`, `✓ Đồng thuận...`, `Lời thuần...`, and `🎧 DSP: từng từ (cache)`, while keeping speech headers clean.
4. **Renderer Subtle Mức 1 Modulation & Guaranteed Zero-Overlap (`renderer/{kinetic,karaoke,scroll,mod}.rs`):**
   - Render-thread `smooth_prosody_step` converges smoothly across 120–240 Hz frames with zero staircase jumps.
   - Kinetic dense 6-word speech burst + oversized long word with maximal opposing prosody (`stress = 1.0`, `pitch_rel = ±1.0`, active word at `live_active_scale_mult = 1.05`) preserves strict zero bounding-box overlap AND window bounds `[8.0, dip_w - 8.0]`; passing function words (`emphasis = 0.76`) attenuate acoustic bloom (`~0.55x`) vs content words (`emphasis >= 1.0`); sustained active words (`word_dur >= 1.0s`) boost active glow when `speech_energy > 0` while staying `0` on silence; `is_live_wall_mode` suppresses word latching; pause flow easing stays in `0.78..=1.0`.
   - Karaoke (`±2.2` vertical clip, `1.3..1.65` spread, `-1.4..0.0` breath, sustained hold glow on long word bubbles `> 0.45s` vs `0.0` on whole-line fallback / silence) and Soft Scroll (`1.0..1.035` scale, `±1.4` offset, `dist >= 0.35` zero effect) verify exact default parity and bounded output.
5. **Config & Extension Verification:**
   - Legacy `native_config.json` without `prosody_enabled` deserializes with `prosody_enabled == true`.
   - `node --check` + DOM ID (`chkAppProsody`, `chkAppProsodySub`) + manifest + `isAllowedReleaseUrl` checks pass.
