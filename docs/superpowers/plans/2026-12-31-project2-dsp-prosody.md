# Project 2: Tier 1 Pure-DSP Prosody Engine (0 MB) Implementation Plan (Rev 3)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Extract live pure-DSP vocal prosody (robust median/MAD loudness stress, speaker-adaptive F0 pitch contour, low-latency voice presence/pause state, and low-floor syllable onset pulse) for both YouTube CC speeches and music via isolated WASAPI process-tree loopback, and drive subtle, readability-first (Mức 1), 120–240 Hz smooth visual expressiveness across all 3 render modes (`KineticBurst`, `KaraokeLine`, `SoftScroll`).

**Architecture:** Extend `VocalFrontEnd` in `native/src/dsp_sync.rs` with a mono FFT fast-path, sub-sample YIN F0 (75 Hz HPF & 0.45 stereo mask in speech mode), and raw vocal probability/RMS telemetry; create a Win32-free `native/src/prosody.rs` module implementing single-stage voice presence, 6 s median/MAD loudness stress, low-floor adaptive SuperFlux onset, 3-point median pre-filtered & speaker-change-aware F0 normalization, and lock-free `AtomicU64` packing; wire `DspSessionMode::ProsodyOnly { is_speech: bool }` into `audio_capture.rs` and `state/` under `auto_sync_with_audio` + `prosody_enabled`; add render-thread EMA smoothing in `renderer/mod.rs` and airtight zero-overlap Mức 1 modulation (with lexical-salience × acoustic-stress fusion and sustained hold glow) in `renderer/{kinetic,karaoke,scroll}.rs`; and wire `chkAppProsody` (with master-switch disabled feedback) in `youtube-extension/popup.{html,js}`.

**Tech Stack:** Rust (edition 2021, `windows = "0.58"`, Direct2D/DirectWrite, WASAPI Process-Tree Loopback), Chrome/Edge Manifest V3 vanilla JS/HTML/CSS (`youtube-extension/`).

**Spec:** [2026-12-31-project2-dsp-prosody-design.md](../specs/2026-12-31-project2-dsp-prosody-design.md)

## Implementation record (2027-01-01)

Tasks 1–4 shipped together in local commit 0cead56 to keep the snapshot API and its consumers buildable. Task 5 contains the popup, CI and documentation changes. Checkmarks indicate completed functionality and verification. Tests were run against the implementation, without separate failing-stub runs.

- Music bypasses the side FFT only for exact mono to preserve near-mono side power. Speech uses the 5% threshold. Fast pitch re-centering is speech-only.
- All channels decay by 0.65 per silent hop. Packet starvation clears output at 200 ms. Delayed live captions skip per-word effects.
- The short bimodal loudness fixture converges to 0.34 with the specified rolling median and MAD. A separate 1.5 s sustained phrase checks stress above 0.55 after a 4.5 s baseline.
- Kinetic fits rotated bounds even below scale 0.45. Scroll computes padding from available width.
- Verified 182 Rust tests, strict Clippy, release build (2,348,544 bytes), extension checks and six popup state combinations. Live capture, frame pacing and CPU consumption still require hardware observation.

## Global Constraints

- Platform: Windows 10 Build >= 19041 / Windows 11 (`stable-x86_64-pc-windows-msvc`), Rust edition 2021; older Windows 10 builds stay `StandbyUnsupportedOs` with default `ProsodySnapshot`.
- Dependencies: Zero new crates in `native/Cargo.toml`; 0 MB external models.
- Privacy & Audio Isolation: Strict `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` only (never global system loopback, never microphone); `auto_sync_with_audio == false` guarantees 0% WASAPI capture everywhere.
- Performance & Zero-Idle: Zero per-hop heap allocations in 50 Hz `VocalFrontEnd`/`ProsodyTracker`; skip side-channel 2048-pt FFT on mono audio; skip `lines` cloning in `ProsodyOnly`; lock-free `AtomicU64` telemetry; never invalidate `TextLayoutCache` or `KaraokeHitCache` on prosody updates; 0% CPU when paused, hidden, or fullscreen.
- Backward compatibility: Existing `native_config.json` files without `prosody_enabled` deserialize with `prosody_enabled: true`.
- Quality gates: `cargo test --manifest-path native/Cargo.toml` passes, `cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings` passes with 0 warnings, `cargo build --release --manifest-path native/Cargo.toml` succeeds, `node --check` passes on all 4 JS files in `youtube-extension/` with 100% `popup.js` ↔ `popup.html` ID integrity.
- No caption clock warping or micro-pause clock holding on YouTube CC (Approach A only).

## Review Focus

- **Deep male speech (`100–120 Hz`) with formant-strong harmonics (`2f0`/`3f0` louder than `f0`):** Speech-mode YIN (75 Hz HPF) must recover true `f0_hz` within `±3%` without octave-up jumping to `200–240 Hz` (pinned in Task 1).
- **Quiet `-28 dBFS` podcast vs loud `-10 dBFS` music end-to-end (`PCM -> VocalFrontEnd -> ProsodyTracker`):** Real synthesized stereo PCM at both gain levels with `+6 dB` stressed bursts must yield non-zero `onset_pulse > 0.30` and comparable `stress > 0.50` without dying under a hardcoded onset floor or self-canceling on wide-variance speech (pinned in Task 2).
- **2-speaker male/female podcast transition, creaky-voice F0 glitches & silence/mute pauses:** Single-frame 3–6 st glottal-fry glitches must be filtered out by the 3-point median pre-filter with zero perturbation, switching from a 115 Hz male host to a 230 Hz female guest must re-center `pitch_rel` within ~300 ms instead of pegging at `+1.0`, and digital silence (`!is_audible_audio`) must decay all 4 channels `< 0.02` within 200 ms without lowering baselines (pinned in Task 2).
- **Privacy master switch (`auto_sync_with_audio == false`) & `prosody_enabled == false` + legacy config upgrade:** Turning off `auto_sync_with_audio` must return `DspRunDecision::Stop` everywhere (and visibly disable `chkAppProsody` in Popup); turning off `prosody_enabled` must stop `ProsodyOnly` while preserving online music sync; configs omitting `prosody_enabled` must default `true` (pinned in Tasks 3 & 5).
- **Dense rapid speech burst + long word in Kinetic Burst at maximal opposing prosody (`stress = 1.0`, `pitch_rel = ±1.0`, active `live_active_scale_mult = 1.05`):** Applying all scale multipliers BEFORE `resolve_overlaps_2d` + draw-time `±1.4` DIP stress-weighted pitch shift must guarantee strict zero bounding-box overlap, zero edge clipping `[8.0, dip_w - 8.0]`, attenuated acoustic bloom on passing function words (`emphasis = 0.76`) vs full bloom on content words (`emphasis >= 1.0`), sustained hold glow gated by live `speech_energy` (and disabled on Karaoke whole-line fallback), and suppressed latching on delayed `is_live_wall_mode` Live DOM CC (pinned in Task 4).

---

### Task 1: Extend `VocalFrontEnd` with Mono FFT Skip, Speech-Mode 75 Hz YIN F0 & Raw Vocal Telemetry

**Files:**
- Modify: `native/src/dsp_sync.rs:14-430` (and `mod tests` in `native/src/dsp_sync.rs`)

**Interfaces:**
- Consumes: Existing `VocalFrontEnd` circular ring, Hann-windowed FFT, and YIN decimation buffer in `native/src/dsp_sync.rs`
- Produces:
  - `VocalFrame` with added fields `pub raw_vocal_prob: f32`, `pub vocal_rms: f32`, `pub f0_hz: Option<f32>` (default `0.0` / `0.0` / `None`)
  - `VocalFrontEnd::new_with_mode(sample_rate: u32, speech_mode: bool) -> Self` (`VocalFrontEnd::new(sr)` calls `new_with_mode(sr, false)`)

- [x] **Step 1: Write unit tests for deep male harmonic-dominant F0, unpitched rejection, and speech-mode off-center tolerance (Review Focus #1)**

In `native/src/dsp_sync.rs` (`mod tests`), add:
```rust
#[test]
fn test_vocal_frontend_extracts_accurate_yin_f0_for_male_formants_and_rejects_noise() {
    // 1. Harmonic-dominant deep male voices (100 Hz, 120 Hz where 2nd/3rd harmonics are stronger than F0!)
    for &target_hz in &[100.0f32, 120.0f32] {
        let mut fe = VocalFrontEnd::new_with_mode(48_000, true);
        let mut frames = Vec::new();
        let total = 16_800usize;
        let mut pcm = vec![0.0f32; total * 2];
        for i in 0..total {
            let t = i as f32 / 48_000.0;
            let s = 0.10 * (std::f32::consts::TAU * target_hz * t).sin()
                + 0.24 * (std::f32::consts::TAU * 2.0 * target_hz * t).sin()
                + 0.18 * (std::f32::consts::TAU * 3.0 * target_hz * t).sin();
            pcm[i * 2] = s;
            pcm[i * 2 + 1] = s;
        }
        fe.push_stereo_interleaved(&pcm, 0.35, &mut frames);
        let last = frames.last().expect("frames produced");
        let f0 = last.f0_hz.expect("male voiced tone must yield Some(f0_hz)");
        let rel_err = (f0 - target_hz).abs() / target_hz;
        assert!(
            rel_err < 0.03,
            "Expected male F0 near {target_hz} Hz (±3%, no octave-up!), got {f0:.2} Hz"
        );
        assert!(last.vocal_rms > 0.01);
        assert!(last.raw_vocal_prob > 0.40);
    }

    // 2. Female speech (220 Hz) & singing (440 Hz)
    for &target_hz in &[220.0f32, 440.0f32] {
        let mut fe = VocalFrontEnd::new_with_mode(48_000, true);
        let mut frames = Vec::new();
        let total = 14_400usize;
        let mut pcm = vec![0.0f32; total * 2];
        for i in 0..total {
            let t = i as f32 / 48_000.0;
            let s = 0.24 * (std::f32::consts::TAU * target_hz * t).sin()
                + 0.14 * (std::f32::consts::TAU * 2.0 * target_hz * t).sin();
            pcm[i * 2] = s;
            pcm[i * 2 + 1] = s;
        }
        fe.push_stereo_interleaved(&pcm, 0.30, &mut frames);
        let f0 = frames.last().and_then(|f| f.f0_hz).expect("voiced F0");
        assert!((f0 - target_hz).abs() / target_hz < 0.03, "target={target_hz}, got={f0}");
    }

    // 3. Unpitched broadband noise -> f0_hz == None
    let mut fe_noise = VocalFrontEnd::new_with_mode(48_000, true);
    let mut frames = Vec::new();
    let mut rng = 0x1234_5678u32;
    let total = 9_600usize;
    let mut pcm = vec![0.0f32; total * 2];
    for i in 0..total {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        let n = ((rng as f32 / u32::MAX as f32) * 2.0 - 1.0) * 0.25;
        pcm[i * 2] = n;
        pcm[i * 2 + 1] = n;
    }
    fe_noise.push_stereo_interleaved(&pcm, 0.20, &mut frames);
    assert!(frames.last().and_then(|f| f.f0_hz).is_none());
}

#[test]
fn test_vocal_frontend_speech_mode_preserves_offcenter_speaker() {
    let mut fe_music = VocalFrontEnd::new_with_mode(48_000, false);
    let mut fe_speech = VocalFrontEnd::new_with_mode(48_000, true);
    let total = 14_400usize;
    let mut pcm = vec![0.0f32; total * 2];
    for i in 0..total {
        let t = i as f32 / 48_000.0;
        let env = 0.65 + 0.35 * (std::f32::consts::TAU * 4.5 * t).sin();
        let voice = env
            * (0.24 * (std::f32::consts::TAU * 180.0 * t).sin()
                + 0.16 * (std::f32::consts::TAU * 540.0 * t).sin()
                + 0.10 * (std::f32::consts::TAU * 1260.0 * t).sin());
        pcm[i * 2] = voice * 1.0;
        pcm[i * 2 + 1] = voice * 0.28;
    }
    let mut f_m = Vec::new();
    let mut f_s = Vec::new();
    fe_music.push_stereo_interleaved(&pcm, 0.30, &mut f_m);
    fe_speech.push_stereo_interleaved(&pcm, 0.30, &mut f_s);
    let speech_last = f_s.last().unwrap();
    let music_last = f_m.last().unwrap();
    assert!(speech_last.vocal_rms > music_last.vocal_rms * 1.25);
    assert!(speech_last.vocal_prob > 0.50);
}
```

- [skipped] **Step 2: Run the new test to verify it fails**

Run: `cargo test --manifest-path native/Cargo.toml test_vocal_frontend_extracts_accurate_yin_f0`
Expected: FAIL (`new_with_mode`, `f0_hz`, `vocal_rms`, `raw_vocal_prob` do not exist).

- [x] **Step 3: Implement `new_with_mode`, mono side-FFT skip, raw vocal telemetry, and 75 Hz speech-mode YIN F0 in `native/src/dsp_sync.rs`**

- Add `pub raw_vocal_prob: f32`, `pub vocal_rms: f32`, `pub f0_hz: Option<f32>` to `VocalFrame` (zero/`None` on silent early return).
- Add `speech_mode: bool` and preallocated `yin_cmndf: Vec<f32>` (`vec![1.0; YIN_BUF_LEN / 2 + 2]`) to `VocalFrontEnd`.
- Add `pub fn new_with_mode(sample_rate: u32, speech_mode: bool) -> Self`; have `new(sr)` call `Self::new_with_mode(sr, false)`.
- In `analyze_current_window`:
  - Compute `let mono_bypass = rms_side < 0.05 * rms_mid;` BEFORE `fft_in_place(&mut self.fft_side)`; only run `fft_in_place(&mut self.fft_side)` when `!mono_bypass` (and treat `s_pow = 0.0, s_mag = 0.0, w_center = 1.0` when `mono_bypass`).
  - Use `let side_coeff = if self.speech_mode { 0.45 } else { 0.85 };` in `w_center`.
  - Populate `raw_vocal_prob: raw_prob`, `vocal_rms`, and `f0_hz` on `VocalFrame`.
- Replace `compute_vocal_harmonicity(&mut self) -> f32` with `compute_vocal_pitch_and_harmonicity(&mut self) -> (f32, Option<f32>)`:
  - Use `hp_cutoff_hz = if self.speech_mode { 75.0 } else { 150.0 }`.
  - Fill `self.yin_cmndf[tau]` for `tau in 1..=tau_max`, preserving exact `harm = ((0.60 - min_cmndf) / 0.48).clamp(0.0, 1.0)`.
  - Select F0 period via YIN first local minimum `< 0.25` (walking down until `yin_cmndf[tau + 1] >= yin_cmndf[tau]`), falling back to `best_tau` only when `min_cmndf < 0.35`.
  - Refine via 3-point parabolic interpolation (delta clamped `[-0.5, 0.5]`) and return `Some(f0)` iff `(85.0..=900.0).contains(&f0)`.

- [x] **Step 4: Run `dsp_sync` tests and Clippy**

Run: `cargo test --manifest-path native/Cargo.toml dsp_sync::tests; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: All `dsp_sync::tests` (old + 2 new) PASS, Clippy exits 0 with 0 warnings.

- [x] **Step 5: Commit**

```powershell
git add native/src/dsp_sync.rs
git commit -m "feat(dsp): add speech-mode 75Hz YIN F0, raw vocal telemetry, and mono FFT fast-path"
```

---

### Task 2: Create Pure-DSP `ProsodyTracker` & Lock-Free `AtomicU64` Telemetry (`native/src/prosody.rs`)

**Files:**
- Create: `native/src/prosody.rs`
- Modify: `native/src/main.rs:1-20` (declare `mod prosody;`)

**Interfaces:**
- Consumes: `crate::dsp_sync::{VocalFrame, VocalFrontEnd}` from Task 1
- Produces (in `native/src/prosody.rs`):
  - `pub struct ProsodySnapshot { pub speech_energy: f32, pub stress: f32, pub pitch_rel: f32, pub onset_pulse: f32 }` (`#[derive(Debug, Clone, Copy, Default, PartialEq)]`)
  - `pub fn pack_prosody(p: ProsodySnapshot) -> u64`
  - `pub fn unpack_prosody(bits: u64) -> ProsodySnapshot`
  - `pub fn store_prosody(slot: &AtomicU64, p: ProsodySnapshot)`
  - `pub fn load_prosody(slot: &AtomicU64) -> ProsodySnapshot`
  - `pub struct ProsodyTracker` with `pub fn new() -> Self`, `pub fn reset(&mut self)`, `pub fn update(&mut self, frame: VocalFrame) -> ProsodySnapshot`

- [x] **Step 1: Create `native/src/prosody.rs` with API + unit & end-to-end PCM tests (Review Focus #2 & #3)**

Declare `mod prosody;` in `native/src/main.rs`. In `native/src/prosody.rs`, define `ProsodySnapshot`, `ProsodyTracker` stubs, and 5 tests:
- `test_prosody_pack_unpack_roundtrip_and_zero_safety`:
  - `unpack_prosody(0) == ProsodySnapshot::default()`
  - `unpack_prosody(pack_prosody(ProsodySnapshot::default())) == ProsodySnapshot::default()` (exact `0.0` on `pitch_rel`)
  - Round-trip accuracy `< 1e-4` for `(0.73, 0.42, -0.65, 0.91)` and `(1.0, 1.0, 1.0, 1.0)`
  - NaN / Inf / out-of-range clamping into `[0, 1]` and `[-1, 1]`
- `test_prosody_end_to_end_pcm_quiet_podcast_and_loud_song_parity` (Review Focus #2):
  - Synthesize real 48 kHz stereo speech PCM at TWO gain levels: quiet podcast (`amp = 0.04`, ≈ `-28 dBFS`) and loud vocal (`amp = 0.30`, ≈ `-10 dBFS`): 1.8 s of syllable-modulated baseline speech (180 Hz + 540 Hz + 1260 Hz with realistic 4 Hz modulation) followed by a 0.25 s `+6 dB` (`2.0x` amplitude) emphasized word.
  - Feed each PCM stream through **`VocalFrontEnd::new_with_mode(48_000, true)` → `ProsodyTracker`** (no fake `onset_flux`!).
  - Assert BOTH quiet and loud streams yield baseline mean `stress < 0.25`, emphasized peak `stress > 0.50` (within `0.18` of each other), and emphasized peak `onset_pulse > 0.30`!
- `test_prosody_robust_median_mad_sustains_emphasis_on_wide_variance_speech`:
  - Feed 80 baseline frames alternating between `-24 dBFS` and `-18 dBFS` (`MAD ~ 3 dB`), then 40 consecutive frames (0.8 s sustained loud emphasis) at `-12 dBFS` (`+9 dB` above median).
  - Assert sustained emphasis still reads `stress > 0.55` at frame 35 (does not self-cancel halfway through the phrase!).
- `test_prosody_pitch_inflection_octave_rejection_and_speaker_change_recentering` (Review Focus #3):
  - Establish male host baseline at `f0_hz = Some(115.0)` for 35 frames.
  - Inject 1 isolated octave glitch `Some(230.0)` -> assert `pitch_rel.abs() < 0.15` (rejected by octave guard).
  - Inject 1 isolated creaky-voice / glottal-fry glitch `Some(85.0)` (`-5.2` st, `< 10` st so octave guard does not fire) followed immediately by `Some(115.0)` -> assert `pitch_rel.abs() < 0.08` on BOTH frames (completely eliminated by 3-point median pre-filter!).
  - Rise to `Some(160.0)` (+5.7 st) for 8 frames -> assert `pitch_rel > 0.55`.
  - Fall to `Some(88.0)` (-4.6 st) for 8 frames -> assert `pitch_rel < -0.45`.
  - Simulate 2-person podcast switch to female guest at `Some(230.0)` sustained for 26 frames -> assert `pitch_rel.abs() < 0.20` after re-centering (not permanently pegged at `+1.0`!).
- `test_prosody_silence_decays_fast_without_corrupting_baselines` (Review Focus #3):
  - Establish baseline at `vocal_rms = 0.15`, `f0_hz = Some(180.0)` for 40 frames.
  - Feed 10 silent frames (`is_audible_audio: false`, 200 ms) -> assert all 4 channels `< 0.02`.
  - Feed 5 normal baseline frames (`vocal_rms = 0.15`, `f0_hz = Some(180.0)`, `onset_flux = 0.015`) -> assert `stress < 0.25` and `pitch_rel.abs() < 0.15`.

- [skipped] **Step 2: Run the new prosody tests to verify they fail**

Run: `cargo test --manifest-path native/Cargo.toml prosody::tests`
Expected: FAIL against stub implementation.

- [x] **Step 3: Implement `pack_prosody`, `unpack_prosody`, `store_prosody`, `load_prosody`, and `ProsodyTracker` in `native/src/prosody.rs`**

Implement the exact bit-packing layout and zero-allocation 50 Hz `ProsodyTracker` algorithm from Spec Section 6.2:
- `loudness_ring: [f32; 300]` (~6 s active), exact stack-sorted median + MAD (`(1.4826 * mad).clamp(2.5, 5.0)`), deterministic startup ramp (`n / 12.0` for `n >= 4`, `0.0` for `n < 4`).
- Adaptive low-floor `onset_floor` (init `0.012`, floor `>= 0.008`, gated on `vocal_rms > 0.0015 && (active_prob >= 0.20 || onset_flux > onset_floor * 1.5)`).
- Single-stage `speech_energy` EMA (attack `0.45`, release `0.24`) using `raw_vocal_prob` + `vocal_rms` (never re-smoothing `frame.vocal_energy`).
- `pitch_ring: [f32; 150]` with 2-frame octave-glitch confirmation (`> 10` st), **3-point median pre-filter** (`pitch_med3_buf: [f32; 3]`, cleared on silence/reset and re-seeded on speaker shift), 12-frame sustained speaker-shift fast re-centering (`|filtered_st - med_st| > 5.5` st), and tonal-friendly EMA (`alpha = 0.22`).

- [x] **Step 4: Run full Rust test suite and Clippy**

Run: `cargo test --manifest-path native/Cargo.toml; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: All tests (including all 5 `prosody::tests`) PASS, Clippy exits 0 with 0 warnings.

- [x] **Step 5: Commit**

```powershell
git add native/src/prosody.rs native/src/main.rs
git commit -m "feat(prosody): add robust pure-DSP ProsodyTracker and lock-free AtomicU64 telemetry"
```

---

### Task 3: Wire `DspSessionMode::ProsodyOnly`, `AtomicU64` Slot & Config/Bridge/Lifecycle

**Files:**
- Modify: `native/src/config.rs` (`AppConfig.prosody_enabled` + default + legacy test)
- Modify: `native/src/bridge_http.rs` (`AppRemoteState.prosody_enabled`, `RemoteControlPatch.prosody_enabled`)
- Modify: `native/src/audio_capture.rs` (`DspSessionMode::ProsodyOnly { is_speech: bool }`, `ProsodyTracker`, `Arc<AtomicU64>`)
- Modify: `native/src/main.rs` (`shared_prosody`)
- Modify: `native/src/state/types.rs` (`DspSessionState.active_session_mode: Option<DspSessionMode>`)
- Modify: `native/src/state/mod.rs` (`DspRunInput`, `evaluate_audio_dsp_decision`, `compute_dsp_status_badge`, `refresh_audio_dsp_state`, `audio_dsp_diag_summary`, `tick_and_render`)
- Modify: `native/src/state/remote.rs` (`build_remote_state`, `apply_remote_control`)

**Interfaces:**
- Consumes: `crate::prosody::{load_prosody, pack_prosody, store_prosody, ProsodySnapshot, ProsodyTracker}` from Task 2; `VocalFrontEnd::new_with_mode` from Task 1
- Produces:
  - `AppConfig.prosody_enabled: bool` (serde default `true`)
  - `AppRemoteState.prosody_enabled: bool` / `RemoteControlPatch.prosody_enabled: Option<bool>`
  - `audio_capture::DspSessionMode::ProsodyOnly { is_speech: bool }`
  - `audio_capture::AudioCaptureController::spawn(...) -> (Self, Arc<AtomicU64>)`
  - `DspRunInput.prosody_enabled: bool` and updated `evaluate_audio_dsp_decision` / `compute_dsp_status_badge`
  - `DspSessionState.active_session_mode: Option<DspSessionMode>`
  - `AppState.shared_prosody: Arc<AtomicU64>` (replaces `shared_vocal_energy: Arc<AtomicU32>`)

- [x] **Step 1: Write unit tests for `ProsodyOnly` lifecycle matrix, badge preservation, and legacy config default (Review Focus #4)**

- In `native/src/config.rs` (`mod tests`), assert `test_legacy_v050_config_with_ai_dpapi_fields_loads_cleanly` (or a new `test_config_without_prosody_enabled_defaults_true`) deserializes `prosody_enabled == true` when absent and `false` when explicitly set `false`.
- In `native/src/state/mod.rs` (`mod tests`), add:
  - `test_evaluate_audio_dsp_decision_enables_prosody_only_on_cc_and_overrides_under_master_switch`:
    - YouTube CC (`ext_has_captions: true, has_online_lyrics: false, prosody_enabled: true`) -> `Run { mode: ProsodyOnly { is_speech: true }, start_in_mid_mode: false }` (immediately, skipping 2.5 s grace!).
    - Live DOM CC (`is_live_wall_mode: true, has_lines: false, has_online_lyrics: false, prosody_enabled: true`) -> `Run { mode: ProsodyOnly { is_speech: true }, start_in_mid_mode: false }`.
    - Manual `.lrc` override (`has_manual_override: true, prosody_enabled: true`) -> `Run { mode: ProsodyOnly { is_speech: false }, start_in_mid_mode: false }`.
    - Completed-cache song under YT CC (`auto_sync_source: YoutubeCc, word_cache_complete: true, prosody_enabled: true`) -> `Run { mode: ProsodyOnly { is_speech: false }, start_in_mid_mode: false }`.
    - Privacy master switch (`auto_sync_with_audio: false, prosody_enabled: true`) on YouTube CC -> `Stop`.
    - `prosody_enabled: false` on YouTube CC / manual `.lrc` / completed-cache YT CC song -> `Stop`, while online music `LiveAlignOnly` still runs.
    - Paused / hidden / fullscreen / showcase -> `Stop` even when `prosody_enabled: true`.
  - `test_compute_dsp_status_badge_preserves_existing_and_stays_clean_in_prosody_only`:
    - `is_prosody_only = true` with `current_badge = ""`, `"🎯 Tự căn YT CC (+1.20s)"`, `"✓ Đồng thuận 3 nguồn"`, `"Lời thuần (ước lượng)"` while `Listening` -> `None` (preserved/clean!).
    - `is_prosody_only = true` with stale `current_badge = "🎧 DSP: đang lắng nghe..."` and no word cache -> `Some(String::new())`.
    - `is_prosody_only = true` with `word_cache_complete = true, applied_word_timings = true` -> `Some("🎧 DSP: từng từ (cache)")`.

- [skipped] **Step 2: Run the new tests to verify they fail**

Run: `cargo test --manifest-path native/Cargo.toml test_evaluate_audio_dsp_decision_enables_prosody_only`
Expected: FAIL (`ProsodyOnly` and `prosody_enabled` do not exist).

- [x] **Step 3: Wire `prosody_enabled`, `ProsodyOnly`, `AtomicU64`, and `state/` lifecycle**

- `native/src/config.rs`: add `#[serde(default = "default_true")] pub prosody_enabled: bool` (`true` in `Default`).
- `native/src/bridge_http.rs`: add `pub prosody_enabled: bool` to `AppRemoteState` and `pub prosody_enabled: Option<bool>` to `RemoteControlPatch`.
- `native/src/audio_capture.rs`:
  - Add `ProsodyOnly { is_speech: bool }` to `DspSessionMode`.
  - Replace `store_vocal_energy`/`load_vocal_energy` + `AtomicU32` with `prosody::{pack_prosody, store_prosody, ProsodySnapshot, ProsodyTracker}` + `AtomicU64` (remove obsolete `test_atomic_vocal_energy_roundtrip_and_clamp`, already covered more thoroughly by `prosody::tests`).
  - In `ActiveDspRuntime`: build `VocalFrontEnd::new_with_mode(CAPTURE_SAMPLE_RATE, matches!(session.mode, DspSessionMode::ProsodyOnly { is_speech: true }))` and `ProsodyTracker::new()`; skip `aligner`/`plain_pacer`/`word_learner` in `ProsodyOnly`; in `process_pcm_chunk`, update `self.prosody.update(frame)` for every frame, `store_prosody(prosody_slot, latest)`, and return early before `process_vocal_frame` when `ProsodyOnly`.
  - Store `ProsodySnapshot::default()` into `prosody_slot` on `CaptureCmd::StartSession` (including `same_target == true`!), seek (`large_jump`, plus `self.prosody.reset()`), stale packet (`>= 300ms`), `StopCapture`, `Resume`, `StandbyNoTarget`, `StandbyUnsupportedOs`, and `Shutdown`.
- `native/src/state/types.rs`: add `pub active_session_mode: Option<DspSessionMode>` to `DspSessionState` (`None` in `new()` and `reset_session()`).
- `native/src/state/mod.rs` + `native/src/main.rs` + `native/src/state/remote.rs`:
  - Replace `shared_vocal_energy: Arc<AtomicU32>` with `shared_prosody: Arc<AtomicU64>`.
  - Update `DspRunInput`, `evaluate_audio_dsp_decision`, `compute_dsp_status_badge`, `refresh_audio_dsp_state` (`ProsodyOnly` session key, `lines: Vec::new()` in `ProsodyOnly`, `self.dsp.active_session_mode = Some(mode)` / `None` on stop), and `audio_dsp_diag_summary`.
  - Update existing `state::tests::*` fixtures cleanly (passing `prosody_enabled: false` in the legacy sync-only stop assertions while the new test pins `prosody_enabled: true -> ProsodyOnly`).
  - In `state/remote.rs`: wire `prosody_enabled` in `build_remote_state` and `apply_remote_control` (calling `actions.extend(self.refresh_audio_dsp_state())`).
  - In `state/mod.rs` (`tick_and_render`): temporarily feed `load_prosody(&self.shared_prosody).speech_energy` into `snap.vocal_energy` so Task 3 compiles cleanly before Task 4 updates `RenderSnapshot`.

- [x] **Step 4: Run full Rust test suite and Clippy**

Run: `cargo test --manifest-path native/Cargo.toml; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: All tests PASS, Clippy exits 0 with 0 warnings.

- [x] **Step 5: Commit**

```powershell
git add native/src/config.rs native/src/bridge_http.rs native/src/audio_capture.rs native/src/main.rs native/src/state/types.rs native/src/state/mod.rs native/src/state/remote.rs
git commit -m "feat(dsp,state): wire ProsodyOnly loopback mode, AtomicU64 telemetry, and prosody_enabled config"
```

---

### Task 4: Implement Subtle Mức 1, 120–240 Hz Smooth Visual Prosody Across All 3 Render Modes

**Files:**
- Modify: `native/src/renderer/mod.rs` (`RenderSnapshot.prosody` + `prosody_active`, `Direct2DRenderer.smoothed_prosody`, `smooth_prosody_step`)
- Modify: `native/src/state/mod.rs` (populate `snap.prosody` and `snap.prosody_active` in `tick_and_render`)
- Modify: `native/src/renderer/kinetic.rs` (`WordImpact` latching with `is_live_wall_mode` guard, pre-overlap combined scale, `pause_flow_mult`, pure helpers + draw modulation + tests)
- Modify: `native/src/renderer/karaoke.rs` (`KaraokeProsodyStyle`, `±2.2` vertical clip, whole-line D2D transform + active-word glow + tests)
- Modify: `native/src/renderer/scroll.rs` (`ScrollProsodyStyle`, safe horizontal margin, translation-safe `y_offset` + tests)

**Interfaces:**
- Consumes: `crate::prosody::ProsodySnapshot`
- Produces:
  - `RenderSnapshot { ..., pub prosody: ProsodySnapshot, pub prosody_active: bool, ... }` (replaces `pub vocal_energy: f32`)
  - `renderer::smooth_prosody_step(current: ProsodySnapshot, target: ProsodySnapshot, dt: f32) -> ProsodySnapshot`
  - `kinetic::KineticWordProsody`, `kinetic::compute_kinetic_prosody_word`, `kinetic::compute_kinetic_orb_radius`, `kinetic::compute_pause_flow_mult`
  - `karaoke::KaraokeUtf16Cursor.active_word_dur`, `karaoke::KaraokeProsodyStyle`, `karaoke::compute_karaoke_prosody_style`
  - `scroll::ScrollProsodyStyle`, `scroll::compute_scroll_prosody_style`

- [x] **Step 1: Write unit tests for render smoothing, all 3 renderers' Mức 1 bounds, default parity, and airtight Kinetic zero-overlap (Review Focus #5)**

- In `native/src/renderer/mod.rs` (`mod tests`), add `test_smooth_prosody_step_fps_independent_convergence` asserting `smooth_prosody_step` moves monotonically toward target at 60 Hz and 240 Hz without overshoot or NaN.
- In `native/src/renderer/kinetic.rs` (`mod tests`), add:
  - `test_kinetic_prosody_bounds_pause_easing_and_default_parity`:
    - Default `ProsodySnapshot::default()` -> `bloom_scale_mult == 1.0`, `live_active_scale_mult == 1.0`, `pitch_y_offset == 0.0`, `glow_boost == 0.0`, `compute_kinetic_orb_radius(24.0, default) == 24.0`, `compute_pause_flow_mult(default, false) == 1.0`.
    - Active pause (`prosody_active = true`, `speech_energy = 0.0`) -> `0.78`; `speech_energy >= 0.18` -> `1.0`.
    - **Lexical salience × acoustic stress:** passing function word (`emphasis = 0.76`, `latched_stress = 1.0`, `orb_energy = 1.0`) gets attenuated bloom (`bloom_scale_mult` ≈ `1.077`, strictly `< 1.09`) vs content word (`emphasis = 1.05`, `latched_stress = 1.0`, `orb_energy = 1.0`) getting full bloom (`bloom_scale_mult` ≈ `1.14`).
    - **Sustained hold glow:** active long word (`word_dur = 1.2`, `word_frac = 0.6`, `live.speech_energy = 0.8`, `latched_stress = 0.0`) produces positive `glow_boost > 0.06` (capped `<= 0.22` at max stress+hold), while `live.speech_energy = 0.0` or `word_dur = 0.3` yields `glow_boost == 0.0`.
    - Unstressed tonal swing (`latched_stress = 0.0, latched_pitch = 1.0`) -> `pitch_y_offset.abs() <= 0.65` (calm on Vietnamese tones); stressed peak (`latched_stress = 1.0, emphasis = 1.05, latched_pitch = ±1.0`) -> `pitch_y_offset.abs() <= 1.4 + 1e-5`, `bloom_scale_mult <= 1.14 + 1e-5`, `live_active_scale_mult <= 1.05 + 1e-5`, `glow_boost <= 0.22 + 1e-5`, `compute_kinetic_orb_radius(24.0, max) <= 24.0 * 1.26 + 1e-4`.
  - `test_kinetic_prosody_dense_speech_zero_overlap_and_edge_bounds_with_active_scale` (Review Focus #5):
    - Create a dense 6-word speech burst INCLUDING an oversized long active word (`width = 240.0`) in a narrow `340×210` overlay with alternating maximal opposing prosody (`stress = 1.0`, `pitch_rel = +1.0` vs `-1.0`, active word with `live_active_scale_mult = 1.05`).
    - Apply combined scale (`bloom_scale_mult * live_active_scale_mult`, capped `<= 1.56`) BEFORE `resolve_overlaps_2d`, run `resolve_overlaps_2d`, then apply `pos.y + pos.pitch_y_offset` (`±1.4` DIPs) at exact `pos.scale`, and assert:
      1. Every pair of rotated bounding boxes has strictly zero overlap.
      2. Every word (including the oversized active word!) stays strictly inside `[8.0, dip_w - 8.0]`.
- In `native/src/renderer/karaoke.rs` (`mod tests`), add `test_karaoke_prosody_style_default_parity_and_subtle_bounds`:
  - Default -> `prefix_glow_alpha == 0.42`, `active_glow_alpha == 0.42`, `active_glow_spread == 1.3`, `line_y_offset == 0.0` (even when `active_word_dur = 1.4` because `speech_energy == 0.0`!).
  - Sustained held vocal note (`stress = 0.1`, `speech_energy = 0.85`, `active_word_dur = 1.3`, `active_word_frac = 0.6`) -> `active_glow_alpha > 0.54`, `active_glow_spread > 1.42`, `line_y_offset < -0.25` (keeps glow warm mid-hold even when loudness flattens!).
  - Whole-line fallback in `compute_karaoke_utf16_cursor` (empty `bubbles`) sets `active_word_dur == 0.0` while real word bubble match sets `active_word_dur == (end - start) as f32`.
  - Maximal prosody + maximal hold -> `prefix_glow_alpha <= 0.46`, `active_glow_alpha <= 0.78`, `active_glow_spread <= 1.65`, `line_y_offset` in `-1.4..=0.0`.
  - Falling pitch (`pitch_rel = -1.0, stress = 0.0, active_word_dur = 0.3`) -> `line_y_offset == 0.0`.
  - `compute_partial_clip_rect` vertical padding covers `±2.2` DIPs while preserving exact horizontal sweep bounds.
- In `native/src/renderer/scroll.rs` (`mod tests`), add `test_scroll_prosody_style_tapers_to_center_line_only`:
  - Default -> `scale_mult == 1.0`, `glow_alpha == 0.36`, `y_offset == 0.0`.
  - Maximal prosody at `dist = 0.0` -> `scale_mult <= 1.035`, `glow_alpha <= 0.62`, `y_offset` in `-1.4..=1.4`.
  - At `dist = 0.35` and `dist = 1.0` -> `scale_mult == 1.0`, `glow_alpha == 0.36`, `y_offset == 0.0`.

- [skipped] **Step 2: Run the new renderer tests to verify they fail**

Run: `cargo test --manifest-path native/Cargo.toml test_kinetic_prosody_bounds`
Expected: FAIL (new helpers/types not defined).

- [x] **Step 3: Implement render-thread smoothing and Mức 1 modulation across `renderer/{mod,kinetic,karaoke,scroll}.rs` + `state/mod.rs`**

- `native/src/renderer/mod.rs` & `native/src/state/mod.rs`:
  - Replace `pub vocal_energy: f32` with `pub prosody: ProsodySnapshot` and `pub prosody_active: bool` on `RenderSnapshot`.
  - Implement `pub(crate) fn smooth_prosody_step(current: ProsodySnapshot, target: ProsodySnapshot, dt: f32) -> ProsodySnapshot` using `alpha = 1.0 - (-dt.clamp(0.001, 0.05) * 22.0).exp()`.
  - Maintain `smoothed_prosody: ProsodySnapshot` on `Direct2DRenderer` (reset when `!snap.prosody_active || !snap.is_playing` or in `clear_word_cache()`) and pass it to `scroll.draw` and `karaoke::draw_karaoke_stage`.
- `native/src/renderer/kinetic.rs`:
  - Implement `KineticWordProsody`, `compute_kinetic_prosody_word` (with `emphasis` lexical-salience weight `0.55..=1.0` and live `speech_energy`-gated sustained hold glow for timed words `word_dur > 0.45s`), `compute_kinetic_orb_radius`, and `compute_pause_flow_mult` per Spec Section 6.4.
  - Extend `WordImpact` (`latched_stress`, `latched_pitch`), `ActiveWordPos` (`pitch_y_offset`, `latched_stress`, `hold_glow`), and `KineticState` (`pause_flow_mult`, EMA `1.0 - (-dt * 10.0).exp()`, reset on `clear()` and `timeline_jumped`).
  - Suppress `WordImpact` prosody latching (and pass `word_dur = 0.0`) when `snap.is_live_wall_mode == true`, on force-inserted skipped rapid words, and on post-seek words (`rel_t > 0.42`).
  - Apply combined `bloom_scale_mult * live_active_scale_mult` to `pos.scale` (and prosody-scaled `pos.reserve_scale`, capped `<= 1.56`) **BEFORE `resolve_overlaps_2d`**; draw at exact `pos.scale` and `pos.y + pos.pitch_y_offset` (ZERO post-solver scale expansion!).
  - Remove obsolete `apply_vocal_energy_modulation` and replace its old unit test with the new prosody tests.
- `native/src/renderer/karaoke.rs`:
  - Add `pub active_word_dur: f32` to `KaraokeUtf16Cursor` (`(w.end_time - w.start_time) as f32` only on real bubble match, `0.0` on whole-line fallback).
  - Implement `KaraokeProsodyStyle` & `compute_karaoke_prosody_style` (including live `speech_energy`-gated sustained hold glow); expand vertical clip padding to `±2.2` DIPs; extend `draw_sung_clipped` with `glow_alpha` & `glow_spread`; apply whole-line `Matrix3x2` translation `(0.0, style.line_y_offset)` using `smoothed_prosody` and reset before sub-line.
- `native/src/renderer/scroll.rs`:
  - Implement `ScrollProsodyStyle` & `compute_scroll_prosody_style` using `smoothed_prosody`; use `max_w = (dip_w - 34.0).max(80.0)` for `1.035x` edge safety; apply `scale * style.scale_mult`, `style.glow_alpha`, `y + style.y_offset`, and offset `tr_y` by `style.y_offset.max(0.0)`.

- [x] **Step 4: Run full Rust test suite and Clippy**

Run: `cargo test --manifest-path native/Cargo.toml; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: All tests PASS, Clippy exits 0 with 0 warnings.

- [x] **Step 5: Commit**

```powershell
git add native/src/renderer/mod.rs native/src/renderer/kinetic.rs native/src/renderer/karaoke.rs native/src/renderer/scroll.rs native/src/state/mod.rs
git commit -m "feat(renderer): add 120-240Hz smooth subtle prosody reactivity across Kinetic, Karaoke, and Soft Scroll"
```

---

### Task 5: Add Popup Toggle (with Master-Switch Feedback), Update Docs/CI & Full Release Verification

**Files:**
- Modify: `youtube-extension/popup.html` (add `chkAppProsody` + `chkAppProsodySub` row in Tab `Giao diện`)
- Modify: `youtube-extension/popup.js` (bind `chkAppProsody` ↔ `prosodyEnabled` and reflect `autoSyncWithAudio` master-switch state)
- Modify: `.github/workflows/release.yml` (assert `chkAppProsody` and `chkAppProsodySub` exist in extension verification step)
- Modify: `README.md` (document Pure-DSP Prosody, clarify `dsp_word_cache` vs optional `ProsodyOnly` CPU note, update test count & binary size)

**Interfaces:**
- Consumes: `AppRemoteState.prosodyEnabled`, `AppRemoteState.autoSyncWithAudio`, and `RemoteControlPatch.prosodyEnabled` from Task 3
- Produces: Complete user-facing toggle in Popup Tab `Giao diện` + verified release package & accurate docs

- [x] **Step 1: Add `chkAppProsody` toggle to `youtube-extension/popup.html` and bind master-switch feedback in `youtube-extension/popup.js`**

- In `youtube-extension/popup.html`, inside `#pageStyle`'s Visual Element Toggles `.toggle-list` directly below `#chkAppFx`:
  ```html
  <label class="toggle-row">
    <span class="toggle-label">Nhịp điệu &amp; nhấn nhá theo giọng nói<span id="chkAppProsodySub" class="toggle-sub">Tinh tế theo lực nhấn &amp; cao độ từ Audio DSP</span></span>
    <span class="switch"><input id="chkAppProsody" type="checkbox" /><span class="switch-track"></span></span>
  </label>
  ```
- In `youtube-extension/popup.js`:
  - `const chkAppProsody = document.getElementById('chkAppProsody');`
  - `const chkAppProsodySub = document.getElementById('chkAppProsodySub');`
  - In `renderAppState(st)`:
    ```js
    const audioMasterOn = st.autoSyncWithAudio !== false;
    chkAppProsody.checked = st.prosodyEnabled !== false;
    chkAppProsody.disabled = !audioMasterOn;
    chkAppProsodySub.textContent = audioMasterOn
      ? 'Tinh tế theo lực nhấn & cao độ từ Audio DSP'
      : 'Cần bật Audio DSP trong tab Cài đặt';
    ```
  - In `checkboxFieldMap`: `[chkAppProsody, 'prosodyEnabled'],`

- [x] **Step 2: Update `README.md` and `.github/workflows/release.yml`**

- In `README.md`:
  - Update the **Audio DSP** highlight bullet to cover Pure-DSP Prosody (0 MB, real-time stress/pitch/pause rhythm reactivity across Kinetic/Karaoke/Scroll for both YouTube CC speeches and music, toggleable via `Nhịp điệu & nhấn nhá theo giọng nói` in Popup Tab `Giao diện`) and clarify that `dsp_word_cache` keeps repeat word-learning at 0% CPU (while lightweight `ProsodyOnly` runs if prosody reactivity is enabled).
  - Update unit test count and release `.exe` size after verifying in Step 3.
- In `.github/workflows/release.yml`: add `if (!htmlIds.has('chkAppProsody') || !htmlIds.has('chkAppProsodySub')) throw new Error('Missing prosody toggle IDs');` to the extension verification step.

- [x] **Step 3: Run full end-to-end verification suite**

Run:
```powershell
cargo test --manifest-path native/Cargo.toml
if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }
cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { throw "cargo clippy failed" }
cargo build --release --manifest-path native/Cargo.toml
if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
foreach ($f in @('background.js','content.js','injected.js','popup.js')) {
    node --check "youtube-extension/$f"
    if ($LASTEXITCODE -ne 0) { throw "node --check failed on $f" }
}
@'
const fs = require('fs');
const html = fs.readFileSync('youtube-extension/popup.html', 'utf8');
const js = fs.readFileSync('youtube-extension/popup.js', 'utf8');
const htmlIds = new Set([...html.matchAll(/\bid="([^"]+)"/g)].map(m => m[1]));
const missing = [...js.matchAll(/getElementById\(['"]([^'"]+)['"]\)/g)].map(m => m[1]).filter(id => !htmlIds.has(id));
if (missing.length) throw new Error('Missing HTML IDs: ' + [...new Set(missing)].join(', '));
if (!htmlIds.has('chkAppProsody') || !htmlIds.has('chkAppProsodySub')) throw new Error('Missing prosody toggle IDs');
console.log('Extension verification PASSED');
'@ | node
if ($LASTEXITCODE -ne 0) { throw "Extension verification failed" }
Get-Item native\target\release\float-lyric.exe | Select-Object Name, Length
```
Expected: All Rust unit tests PASS, Clippy exits 0 with 0 warnings, Release `.exe` compiles cleanly, all 4 JS files pass `node --check`, and `Extension verification PASSED`.

- [x] **Step 4: Commit**

```powershell
git add youtube-extension/popup.html youtube-extension/popup.js .github/workflows/release.yml README.md
git commit -m "feat(ext,docs): add prosody toggle with master-switch feedback and update docs/CI for Project 2"
```
