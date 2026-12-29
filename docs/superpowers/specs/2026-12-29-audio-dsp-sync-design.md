# Audio DSP Lyric Sync — Design Specification

**Date:** 2026-12-29  
**Status:** Ready for User Approval (Builder Check Completed)  
**Project:** Float Lyric (`native/` + `youtube-extension/`)

---

## 1. Intent & Why

Float Lyric's multi-provider lyrics search and YouTube CC auto-sync (`align.rs`, `clock.rs`) already resolve lyrics accurately across AMLL TTML, LRCLIB, NetEase, Kugou, and QQ Music. However, Float Lyric is currently completely deaf to the playing audio:

- On **Spotify, Apple Music, SoundCloud, local media players (VLC/foobar2000/PotPlayer), and YouTube MVs without compatible CC**, Float Lyric has no live timing reference to detect MV intros, streaming-vs-studio offsets, or unexpected instrumental breaks.
- For **line-level LRC lyrics** (LRCLIB, QQ Music, standard NetEase LRC), word timestamps for Kinetic Burst and Karaoke modes are currently guessed strictly by character length ([lrc.rs](file:///H:/Vibecode/Float_lyric/native/src/lrc.rs#L482-L497)).
- For **Plain (unsynced) lyrics** without YouTube CC, lines scroll uniformly across total track duration regardless of intros or instrumental interludes.

This design introduces a **100% pure-Rust, zero-AI Audio DSP Sync engine** built on **Windows WASAPI Process-Tree Loopback** that preserves Float Lyric's core identity (`~2.5 MB` single `.exe`, `~20–35 MB RAM`, `0% CPU` when paused) while solving both live offset/intro/pause alignment and progressive syllable-level word timing refinement.

---

## 2. Goals, Non-Goals & Anti-Goals

### Goals
1. **Isolated audio capture without cross-talk:** Capture stereo PCM output exclusively from the active music player's process tree on Windows 10 2004+ / Windows 11, ignoring Discord voice chat, games, and system notifications.
2. **Live offset, intro & instrumental-break lock (Milestone 1):** Automatically lock global offset / MV intro (`±30s` when started from the beginning) and perform tight mid-song micro-refinement (`±4s`) into the existing `LyricTimeMap` whenever YouTube CC is absent or unavailable, plus hold lyrics cleanly during unexpected instrumental breaks / DJ drops.
3. **Vocal-gated pacing for Plain lyrics (Milestone 1):** Hold Plain lyrics until the first sustained vocal entry and pause progression during long instrumental breaks (`>= 2.5s`) instead of blind uniform scrolling.
4. **Passive syllable-level word upgrade (Milestone 2):** For line-level LRC tracks, passively detect vocal syllable onsets inside sung lines, align them to line words via monotonic DP, propagate immediately to identical repeated choruses in the same play, and cache learned timings independently for future plays.
5. **Voice-reactive Kinetic polish (Milestone 1):** Feed smoothed live vocal intensity into Kinetic Burst mode's orb glow and word bloom when `fx_enabled == true`.
6. **Zero-overhead idle & full user control:** Sleep at `0% CPU` when paused or when audio sync is unnecessary, expose a synchronized on/off toggle in Tray Menu and Extension Popup, and surface clear status via the existing `sync_status_badge`.

### Non-Goals
- **No AI / ML / neural network models** (no ONNX Runtime, Whisper, Wav2Vec2, Demucs, or downloadable weight files).
- **No arbitrary word-level transcription or free-form Remix verse-jump identification** (pure DSP detects *when* singing and syllable transitions occur, not *which lexical word* was sung).
- **No live destructive word triggering** that guesses and fires individual words in real time on every raw onset spike (avoids visible stuttering on drums/melisma).
- **No microphone capture or audio recording to disk.**
- **No system-wide loopback fallback** (strictly per-process-tree loopback only).

### Anti-Goals (Unacceptable Failure Modes)
- **Never corrupt already-accurate lyrics:** Must never override manual `.lrc` overrides (`overrides/`), user-customized `LyricTimeMap` (`Tap-to-Sync` / manual offset), confirmed YouTube CC alignment (`YtCc*`), or native word-level formats (`TTML`, `YRC`, `KRC`).
- **Never jump to the wrong chorus mid-song:** Mid-song DSP refinement must never apply wide jumps (`> ±4s`).
- **Never break Float Lyric's lightweight profile:** Must not add heavy external crates, bloat the binary beyond `~0.2–0.3 MB` delta, or burn CPU while paused.
- **Never leak Discord/game voice into vocal detection:** If process-tree isolation cannot attach, DSP must enter silent standby rather than tapping system-wide audio.

---

## 3. Hard Constraints

- **Platform:** Windows 10 Version 2004 (Build 19041+) / Windows 11 for `VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`. Graceful standby (no crash, no fallback to system loopback) on earlier builds.
- **Toolchain & Dependencies:** Rust edition 2021, `windows = "0.58"` (adding only needed Win32 Audio/Process COM features such as `Win32_Media_Audio`, `Win32_System_Com_StructuredStorage`, `Win32_System_Threading`, `Win32_System_Diagnostics_ToolHelp` as required). **Zero new third-party DSP/FFT crates** — implement compact pure-Rust radix-2 FFT + STFT internally.
- **Resource Budget:**
  - Additional binary size: `<= 300 KB` release stripped.
  - Additional RAM while active: `<= 4 MB` (fixed ring buffers + 20ms feature history).
  - CPU while active: `<= 2–3%` on a single background thread (`fl-audio`).
  - CPU & capture handles when paused / stopped / unneeded: `0% CPU` (WASAPI client stopped and thread parked on `Condvar` / channel).
- **Privacy:** Output loopback only (never triggers Windows microphone indicator); PCM audio buffers live strictly in ephemeral RAM and are overwritten every hop.

---

## 4. Approaches Considered & Selected

| Approach | Summary | Trade-offs | Decision |
|---|---|---|---|
| **Approach A (Selected)** | **Pure-Rust STFT Mid-Side + Harmonicity VAD, staged in 2 verified Milestones** (M1: Capture + Live VAD/Offset/Intro/Plain + Kinetic FX + UI; M2: Passive Syllable DP Learner + `dsp_word_cache` + repeated-chorus propagation) | Same clean 2-module architecture (`audio_capture.rs`, `dsp_sync.rs`), but validates and tunes singing-voice detection $V(t)$ on real music in M1 before building M2's syllable learner on top of it. Minimizes cross-layer debugging risk. | **Selected by user** |
| **Approach B** | Same STFT Mid-Side + Harmonicity DSP architecture, implemented end-to-end in a single milestone | Delivers both tiers at once, but mixes tuning of vocal isolation $V(t)$ with syllable DP alignment failures when testing on noisy tracks. | Rejected |
| **Approach C** | Time-domain-only DSP (IIR bandpass + amplitude envelope + zero-crossing rate, no FFT) | Smallest code (~150 LOC) and lowest CPU (~0.3%), but cannot perform per-bin Mid-Side stereo vocal masking or harmonicity separation; easily fooled by snare drums, synth leads, and guitars on Pop/EDM/Remix. | Rejected |

---

## 5. System Architecture

Two new focused Rust modules integrate cleanly into the existing event-driven architecture:

```
Windows Music App (Spotify / Chrome / VLC / ...)
        │  WASAPI Process-Tree Loopback (stereo f32 PCM, event-driven)
        ▼
┌─────────────────────────────────────────┐
│ native/src/audio_capture.rs             │  OS thread `fl-audio` (0% CPU when parked)
│ - Target PID resolution from SMTC / Ext │  Strict no-system-fallback policy
│ - ActivateAudioInterfaceAsync           │
│ - Lock-free PCM frame hop delivery      │
└──────────────────┬──────────────────────┘
                   │ 20ms stereo frames (44.1 / 48 kHz)
                   ▼
┌─────────────────────────────────────────┐
│ native/src/dsp_sync.rs                  │  Pure Rust (Win32-free, 100% unit-testable)
│ 1. VocalFrontEnd (STFT Mid-Side + F0    │
│    harmonicity + tonality + 3-6Hz mod)  │
│ 2. LiveDspAligner (M1):                 │
│    - Intro Lock (±30s) / Mid Ref (±4s)  │
│    - Instrumental Pause Gate            │
│    - Plain Vocal-Gated Pacing           │
│ 3. SyllableWordLearner (M2):            │
│    - Vocal-weighted onset flux peaks    │
│    - Language-aware syllable estimator  │
│    - Monotonic DP + Chorus propagation  │
│    - Independent `dsp_word_cache`       │
└──────────┬──────────────────┬───────────┘
           │                  │ AtomicU32 (lock-free `vocal_energy: f32`)
           │ DspSyncEvent     ▼
           ▼          RenderSnapshot -> renderer/kinetic.rs
┌─────────────────────────────────────────┐
│ native/src/state/mod.rs (+ events/menu/ │
│ remote) + clock.rs + bridge_http.rs     │
│ + menu.rs + youtube-extension/popup.*   │
└─────────────────────────────────────────┘
```

### Key Architectural Boundary
- `audio_capture.rs` owns all `unsafe` Win32/COM WASAPI lifecycle and target-process isolation.
- `dsp_sync.rs` is **100% safe, platform-independent Rust** operating purely on `&[f32]` interleaved stereo slices, `SyncedLyrics`, and `f64` timestamps. All signal processing, alignment, plain pacing, syllable DP, and cache serialization logic can be thoroughly unit-tested in `cargo test` without audio hardware.

---

## 6. Detailed Design — Milestone 1 (Live Capture, Vocal Alignment, Plain Pacing, Kinetic FX & UI)

### 6.1 Target Process Isolation (`native/src/audio_capture.rs`)

**Strict Isolation Rule:** Only `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK` with `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` is permitted. Default render endpoint loopback is **never** used.

**Target PID Resolution Order:**
1. **Determine target app identity** from `AppState`:
   - If SMTC drives playback (`!ext_driving`): use `current_smtc_app_id` (e.g. `Spotify.exe`, `chrome.exe`, `msedge.exe`, `AppleMusic`, `vlc.exe`, `foobar2000.exe`).
   - If Chrome/Edge Companion Extension drives playback (`ext_driving`): prefer `current_smtc_app_id` when it names a browser; otherwise match known Chromium/Firefox browser processes (`chrome.exe`, `msedge.exe`, `brave.exe`, `opera.exe`, `vivaldi.exe`, `firefox.exe`) that currently own an **Active** audio session (`AudioSessionStateActive`) in `IAudioSessionManager2`.
2. **Resolve PID via `IAudioSessionManager2`:**
   - Enumerate active audio sessions on the default multimedia render device (`eRender`, `eConsole`).
   - Filter to sessions with state `AudioSessionStateActive` (or fallback to `Inactive` only if matching the exact SMTC app right as playback starts).
   - For each session PID (`IAudioSessionControl2::GetProcessId`), inspect the process executable path (`QueryFullProcessImageNameW`) and, when applicable, its Package Family Name / AUMID (`GetApplicationUserModelId`) to match `source_app_id` case-insensitively.
   - **Browser audio-service child process handling:** Chromium renders audio from a child utility process (`--utility-sub-type=audio.mojom.AudioService`), whose direct PID is already the active audio session PID in `IAudioSessionManager2`. Prefer capturing that active audio-rendering PID directly; if multiple sessions exist under the same browser root process, ascend via `CreateToolhelp32Snapshot` parent PID lookup to the browser root process and capture with `INCLUDE_TARGET_PROCESS_TREE` (capturing all tabs of that browser while excluding Discord/games/system audio).
3. **Activation & Lifecycle:**
   - Call `ActivateAudioInterfaceAsync` with `VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK` and `AUDIOCLIENT_ACTIVATION_PARAMS` (`INCLUDE_TARGET_PROCESS_TREE`, `TargetProcessId = pid`).
   - Initialize `IAudioClient` in shared-mode event-driven loopback (`AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK`), requesting `IEEE_FLOAT` stereo (2ch, 48 kHz or 44.1 kHz, `AUTOCONVERTPCM | SRC_DEFAULT_QUALITY` so Windows mixes cleanly to stereo `f32`).
   - Wait on the WASAPI capture event handle + control wake event via `WaitForMultipleObjects` — **zero polling**.
   - On `AUDCLNT_E_DEVICE_INVALIDATED`, process termination, or `WM_POWERBROADCAST` resume: tear down COM interfaces cleanly and re-resolve target PID once playback is active.
   - On any failure to resolve PID or unsupported Windows build (`< 19041`): emit `AudioCaptureState::StandbyNoTarget`, stop capture handles, and park (`0% CPU`). Re-attempt only on track change, source change, or slow 5s retry while actively playing and DSP is still needed.

### 6.2 Activation, Visibility Shutdown & Priority Arbitration (`AppState`)

Audio capture + DSP runs **only** when ALL of the following hold:
1. `cfg.auto_sync_with_audio == true`
2. `clock.is_playing == true` and `!playback_stopped` and `!showcase_active` and `!is_live_wall_mode`
3. **Visibility & Fullscreen zero-CPU rule:** `visible == true` and `!fullscreen_hidden` (hiding via `Ctrl+Alt+H` or entering a fullscreen game/video immediately stops WASAPI capture at `0% CPU`; unhiding mid-track re-attaches in bounded `±4s` mid-song mode and resumes incomplete Role 3 learning).
4. **YouTube CC startup grace window:** When `ext_driving && cfg.auto_sync_with_cc` and `cc_fetch_state.is_empty()` on a newly loaded YouTube track, defer WASAPI activation until `cc_fetch_state` settles (`"ok" | "none" | "pot_gated"`) or a `2.5s` grace timeout expires — eliminating COM start/teardown churn and badge flicker on YouTube tracks that already have CC while still keeping CC-less YouTube MVs inside the `media_t <= 5.0s` Intro Lock window.
5. Track has loaded lyrics (`!lines.is_empty()`) and `!has_manual_override` and `!current_time_map.is_user_customized()`
6. At least one DSP role is actively needed for the current track:
   - **Role 1 — Live Offset/Intro/Pause Lock:** Needed whenever lyrics are synced (`!is_plain`) AND YouTube CC did NOT already produce an active alignment (`YtCc*` not active, and loaded persisted `current_time_map.auto_sync_source != AutoSyncSource::YoutubeCc`).
   - **Role 2 — Plain Vocal-Gated Pacing:** Needed whenever lyrics are `Plain` AND YouTube CC did NOT upgrade them.
   - **Role 3 — Passive Syllable Learning (Milestone 2):** Needed whenever `format == LyricFormat::Lrc` (no native word tags and no Enhanced LRC `<mm:ss.xx>` tags) AND the track's `dsp_word_cache` entry is not yet marked `complete == true` (this role may run even when YouTube CC locked the track offset, without modifying `current_time_map`).
   - **Role 4 — Kinetic Voice Reactivity:** Piggybacks on active capture whenever Role 1, 2, or 3 is running (never wakes the audio thread solely for visual glow when YT CC + TTML/YRC/KRC already have complete sync — preserving `0% CPU` whenever DSP sync isn't needed).

**Auto-Sync Provenance & Toggle-Off Semantics (`clock.rs`, `state/`):**
- Extend `LyricTimeMap` with `#[serde(default)] pub auto_sync_source: AutoSyncSource` (`None | YoutubeCc | CrossProvider | AudioDsp`). Existing persisted `native_config.json` entries with `auto_synced: true` and `auto_sync_source: None` are treated as legacy `YoutubeCc` so saved YT CC alignments remain intact.
- Toggling `auto_sync_with_cc` OFF resets only `YoutubeCc` (and legacy `None`) auto-synced maps — never clobbering an active `AudioDsp` lock.
- Toggling `auto_sync_with_audio` OFF immediately stops capture, resets only `AudioDsp`-sourced `LyricTimeMap` back to identity, and bypasses `dsp_word_cache` (re-parsing the active LRC cleanly without cached DSP word offsets so the user gets an immediate, complete rollback).
- On replay (Play #2): a persisted `YoutubeCc` map stays authoritative (Role 1 skipped even if `ref_cc` is still pending/absent); a persisted `AudioDsp` map warms `LiveDspAligner` at that saved offset in bounded `±4s` micro-refinement mode instead of discarding it to re-run `±30s` Intro Lock.

Whenever capture conditions become false (pause, stop, hidden, fullscreen, manual offset tweak, YT CC completes on a TTML track, or toggle off), `AppState` sends `StopCapture` to `fl-audio`, immediately closing WASAPI capture and zeroing `vocal_energy`.

### 6.3 Pure-Rust Vocal Front-End (`VocalFrontEnd` in `native/src/dsp_sync.rs`)

- **Framing:** Frame size `N = 2048` samples (~42.7 ms @ 48 kHz / ~46.4 ms @ 44.1 kHz), hop `H = 960` samples (~20 ms @ 48 kHz; `882` @ 44.1 kHz) → uniform `50 Hz` feature stream.
- **Window & FFT:** Precomputed Hann window + in-place radix-2 Cooley-Tukey FFT (`~120 LOC`, zero heap allocations per frame).
- **Mid-Side Center-Channel Vocal Masking:**
  - Split stereo frame into `mid[i] = 0.5 * (L[i] + R[i])` and `side[i] = 0.5 * (L[i] - R[i])`.
  - Compute magnitudes `|M(k)|` and `|S(k)|` via FFT.
  - Detect mono tracks automatically: if RMS(`side`) `< 0.05 * RMS(mid)`, set `W_center(k) = 1.0`; otherwise `W_center(k) = clamp((|M(k)| - 0.85 * |S(k)|) / (|M(k)| + 1e-6), 0.0, 1.0)`.
  - Restrict vocal spectrum to `180 Hz – 3800 Hz` (core formant band `300 Hz – 3400 Hz`), attenuating kick/sub-bass (`< 160 Hz`) and hi-hats/cymbals (`> 4500 Hz`).
- **4 Acoustic Singing Features (per 20ms frame):**
  1. **Center Vocal Band Energy & Ratio (`e_ratio`):** Masked center energy in `300–3400 Hz` relative to total frame energy, combined with an asymmetric adaptive loudness tracker (fast rise, slow decay noise floor) so quiet acoustic ballads and loud mastered pop tracks normalize cleanly.
  2. **Harmonicity / Pitch Periodicity (`harm`):** Normalized autocorrelation / YIN-style CMNDF minimum over vocal pitch lags `F0 ∈ [85 Hz, 900 Hz]` computed on the band-limited mid signal (`180–2000 Hz`). Strong periodic peaks separate pitched human vocal cords from unpitched drums, snares, and applause.
  3. **Spectral Tonality (`tonal`):** `1.0 - spectral_flatness` over `300–3400 Hz` (geometric/arithmetic mean ratio of masked power bins), rejecting broadband noise bursts and EDM risers.
  4. **Syllable-Rate Modulation (`mod_score`):** Rolling 1.0s (50-frame) bandpass/DFT energy of the vocal log-envelope in `2.5–7.5 Hz` (characteristic human singing syllable rate & vibrato), down-weighting flat sustained synth pads and organ chords.
- **Outputs per 20ms frame:**
  - `is_audible_audio` (`bool`): `true` iff broadband stereo RMS `>= -55 dBFS` (distinguishes active instrumental music from muted player / browser tab mute / 0%-volume digital silence).
  - `vocal_prob` ($V(t) \in [0, 1]$): weighted fusion of `(e_ratio, harm, tonal, mod_score)` with asymmetric temporal smoothing (attack ~60 ms, release ~180 ms); forced to `0.0` when `!is_audible_audio`.
  - `vocal_energy` ($E(t) \in [0, 1]$): `vocal_prob` scaled by normalized vocal band amplitude above noise floor (written atomically to `Arc<AtomicU32>` for Kinetic FX).
  - `onset_flux` ($\Phi(t) \ge 0$): half-wave rectified positive spectral flux weighted by `W_center(k)` across `300–3400 Hz` (consumed in Milestone 2).

### 6.4 Live Offset, Intro Lock & Vocal Pause Gate (`LiveDspAligner`)

- **Lyric Vocal-Mask Template $L(t)$:**
  - Built once per loaded `SyncedLyrics` at 50 Hz (20ms bins): `1.0` inside each `[line.start_time, line.end_time]`, `0.0` in inter-line gaps, with 100ms linear onset/offset ramps.
- **Playback Continuity & Seek Tracking:**
  - Every `V(t)` sample is stamped with its corresponding `media_t` from `MediaClock` (adjusted for WASAPI capture buffer latency ~20–40ms).
  - Any playback seek discontinuity (`|Δmedia_t - dt| > 0.6s`) flushes the live sliding correlation buffer and clears `started_near_beginning`.
- **Context-Aware Search Bounds:**
  - **Intro / Beginning Lock (`±30.0s`):** Eligible only when capture began with `media_t <= 5.0s` and no seek occurred prior to first lock.
    - Waits until either: (a) a clear first sustained vocal entry (`V(t) >= 0.55` for `>= 0.45s` after `>= 1.0s` of intro silence) PLUS confirmation across at least `10s` of singing/pause activity (`>= 2` phrase transitions), OR (b) `18s` of continuous playback with vocal activity.
    - Searches `Δ ∈ [-30.0s, +30.0s]` (coarse 0.08s step → fine 0.02s refinement) maximizing normalized cross-correlation between observed `V(t)` and `L(t + Δ)` plus a bonus when the first detected vocal onset aligns with `lines[0].start_time` (within `±0.5s`).
    - **Lock Acceptance Gate:** Requires peak correlation `>= 0.48` AND distinctiveness margin `>= 0.08` over the best secondary peak separated by `>= 1.5s`.
  - **Mid-Song Micro-Refinement (`±4.0s`):** Used after initial lock OR whenever playback started/seeked mid-song (`media_t > 5.0s`).
    - Evaluates a rolling `20s` buffer of `V(t)` strictly within `Δ ∈ [cur_offset - 4.0s, cur_offset + 4.0s]`.
    - Applies update only if peak correlation `>= 0.52`, distinctiveness margin `>= 0.07`, and `|Δ_new - Δ_cur| >= 0.18s` (hysteresis prevents oscillation).
- **Updating `LyricTimeMap` & Smooth Transition:**
  - Writes global offset into `current_time_map` with `auto_synced = true` and `auto_sync_source = AutoSyncSource::AudioDsp` (leaving `lyric_rate` intact).
  - For small adjustments (`<= 1.2s`), smoothly eases the displayed offset over `~0.6s` (strictly monotonic forward where possible so Kinetic words never visually rewind); for large intro locks (`> 1.2s`), snaps cleanly and shows a brief status update in `sync_status_badge`.
  - Persists **only** correlation-verified global offset locks via `persist_current_time_map()` (tagged `auto_synced = true`, `auto_sync_source = AudioDsp` so manual edits or YT CC always supersede it).
- **Instrumental / DJ-Drop Vocal Pause Gate (Synced Lyrics — Mute-Safe & Session-Only):**
  - Requires **audible non-vocal music** (`is_audible_audio == true && V(t) < 0.22`) continuously for `>= 2.8s` while `media_to_lyric(media_t)` approaches or enters a line where singing is expected (and the lyric file itself does not already mark an instrumental gap).
  - **Digital-silence / mute bypass:** If `!is_audible_audio` (user muted Spotify/YouTube tab or lowered Windows Volume Mixer to 0%), the Pause Gate immediately bypasses/releases so muting playback **never** freezes or shifts lyrics.
  - While engaged, smoothly holds effective lyric time right before the un-sung line's `start_time` (capped at `45s` max).
  - Releases immediately when vocals return (`V(t) >= 0.48` for `>= 0.20s`). If the audible instrumental break lasted `>= 4.0s`, records a **session-only paired pre-drop + post-drop `TimeAnchor` pair** (`(t_drop_start, l_hold)` and `(t_drop_end, l_hold)`) matching `clock.rs` piecewise-segment invariants so earlier lines stay untouched and the remainder of the song stays locked past the DJ drop — **never** persisted to `native_config.json` to avoid baking transient holds onto disk.

### 6.5 Vocal-Gated Pacing for Plain Lyrics

When `active_cand.is_plain == true` and YT CC forced alignment is unavailable:
- Maintain a DSP-paced lyric clock `plain_vocal_pos: f64` (reset on track load; re-anchored proportionally on user seek).
- **Intro Wait:** Remains at `0.0` (before line 0) while `is_audible_audio == true` until first sustained vocal detection (`V(t) >= 0.50` for `>= 0.35s`), capped at `45s` max wait.
- **Break Freeze (Mute-Safe):** While advancing at the estimated vocal rate (`remaining_lyric_span / estimated_remaining_vocal_time`), if **audible non-vocal music** (`is_audible_audio == true && V(t) < 0.22`) persists for `>= 2.5s`, freezes `plain_vocal_pos` smoothly (capped at `45s` max) until vocals resume (`V(t) >= 0.48` for `>= 0.20s`). On digital silence (`!is_audible_audio`, e.g. muted player), bypasses freezing and advances normally with media time.
- Status pill shows `"🎧 DSP: hãm nhịp lời thuần"`.

### 6.6 Kinetic Voice Reactivity & UI Integration

- **Kinetic FX (`native/src/renderer/mod.rs` & `kinetic.rs`):**
  - Add `pub vocal_energy: f32` to `RenderSnapshot` (`0.0` whenever DSP is inactive or `!cfg.fx_enabled`).
  - Smoothly modulate Kinetic orb outer glow radius/alpha (`1.0 + 0.22 * vocal_energy`) and active word bloom scale (`1.0 + 0.07 * vocal_energy`). Does not alter layout collision AABBs or prevent idle pacer shutdown when paused.
- **Configuration & Persistence (`config.rs`):**
  - Add `#[serde(default = "default_true")] pub auto_sync_with_audio: bool` to `AppConfig`.
- **Tray / Context Menu (`menu.rs` & `state/menu_actions.rs`):**
  - Add `CMD_TOGGLE_AUTO_SYNC_AUDIO` (`1096`) inside *"Đồng bộ && Remix bài này"*, directly below `CMD_TOGGLE_AUTO_SYNC_CC`, labeled `"Tự đồng bộ nhịp bằng giọng hát (Audio DSP)"`.
  - Existing *"Xóa điểm neo && đặt lại nhịp 1.00x"* (`CMD_REMIX_CLEAR_ANCHORS`) and *"Xóa cache"* (`CMD_CLEAR_CACHE`) also reset DSP state / clear DSP word cache.
- **HTTP Bridge & Extension Popup (`bridge_http.rs`, `state/remote.rs`, `youtube-extension/popup.html`, `popup.js`):**
  - Add `auto_sync_with_audio: bool` to `AppRemoteState` and `auto_sync_with_audio: Option<bool>` to `RemoteControlPatch`.
  - Add matching toggle row `"Tự căn nhịp bằng giọng hát (Audio DSP)"` (`#chkAutoSyncAudio`) right below `#chkAutoSyncCc` in the Settings tab.
  - Reuse `#appSyncStatus` (`sync_status_badge`) for concise DSP status:
    - `"🎧 DSP: đang lắng nghe..."`
    - `"🎧 DSP: khóa +1.40s"` / `"🎧 DSP: chuẩn nhịp"`
    - `"🎧 DSP: học từng từ (18/32 câu)"` / `"🎧 DSP: từng từ (cache)"`
    - `"🎧 DSP: hãm nhịp lời thuần"`
    - `"🎧 DSP: chờ tách tiến trình phát"` (shown when active player PID cannot be isolated and no YT CC exists)
  - Include non-sensitive DSP diagnostics (enabled flag, capture state, resolved player label, last lock offset/confidence) in `build_diagnostics_report`.

---

## 7. Detailed Design — Milestone 2 (Passive Syllable Word Learner & Independent Cache)

Built strictly on top of Milestone 1's verified `VocalFrontEnd` once $V(t)$ and `onset_flux` are tuned on real music.

### 7.1 Eligibility
- Runs ONLY when:
  - `active_cand.format == LyricFormat::Lrc`
  - Line has `>= 2` words and did NOT originate from Enhanced LRC (`<mm:ss.xx>`), TTML, YRC, KRC, Plain, or `override`.
  - Live playback passed through `[line.start_time, line.end_time]` continuously without seek, pause, or dropped audio frames, while DSP offset is either locked or within normal alignment (`YT CC` or `DSP` synced).

### 7.2 Multi-Language Syllable Estimator (`estimate_word_syllables`)
- **Vietnamese** (detected via `text_looks_vietnamese` in [align.rs](file:///H:/Vibecode/Float_lyric/native/src/align.rs#L194)): `1` syllable per word (monosyllabic; exact match for V-Pop / Ballad / Rap Việt).
- **CJK (Han / Kana / Hangul):** count of CJK characters in the token (min `1`).
- **English & other Latin scripts:** compact pure-Rust vowel-cluster counter (contiguous `[aeiouy]` groups, subtracting silent trailing `e` except `-le`, clamping to `1..=6`).

### 7.3 Per-Line Onset Harvesting & Monotonic DP Word Alignment
1. Collect all 20ms frames falling inside `[line_media_start - 0.10s, line_media_end + 0.10s]` (mapped via `current_time_map`).
2. Require mean line `vocal_prob >= 0.40` (reject noisy instrumental-only bleed).
3. Extract local peaks of `onset_flux` with minimum inter-peak separation `90ms` above `median + 1.25 * MAD` (adaptive local threshold).
4. Suppose the line has $M$ words with expected cumulative syllable positions $s_0, \dots, s_{M-1}$ and $K$ detected vocal onsets $o_0, \dots, o_{K-1}$:
   - Run Monotonic DP matching each word $i \in [0..M)$ to either a detected onset $o_j$ or an interpolated fallback slot, minimizing deviation from expected syllable-proportional position while rewarding strong vocal onset peaks and enforcing realistic per-word duration bounds (`>= 0.08s` per syllable, `<= 2.6s` unless phrase-final held note).
5. Score line confidence `c ∈ [0.0, 1.0]` from: onset-to-syllable coverage ratio, mean `vocal_prob`, and normalized DP residual.
6. **Quality Gate:** Accept the refined word timings for the line ONLY if `c >= 0.62`. Otherwise retain the existing `lrc.rs` word timings untouched.

### 7.4 Live Repeated-Chorus Propagation
- Key each line by its normalized token sequence (`align_tokens(&line.text)` in `align.rs`, requiring `>= 3` tokens so short fillers like `"oh yeah"` never cross-contaminate).
- When a line achieves `c >= 0.62`, store its relative word onset offsets (`(w.start - line.start) / line_span`) and immediately apply them to any **future** lines in `self.lines` / `self.bubbles` sharing the same normalized token key, identical word count, and compatible line duration (within `±25%`), preserving `finalize_synced_lyrics` strict monotonicity invariants.
- Result: Chorus 2 and Chorus 3 gain learned word-level timing immediately during the very first listen.

### 7.5 Independent Disk Cache (`%APPDATA%\FloatLyric\dsp_word_cache\`) & Incremental Completion
- **Directory:** `%APPDATA%\FloatLyric\dsp_word_cache\` (completely separate from `overrides/` and `lrc_cache/`).
- **Cache Key:** `fnv1a_hex(format!("{scope}|{provider}|{}", fnv1a_hex(&raw_lrc)))` where `scope` matches `track_offset_key` / `vid:<video_id>` — guarantees **instant automatic invalidation** whenever the user switches lyric candidate or a provider updates its LRC.
- **Cache Schema:** Stores `cached_at_unix`, `version`, `complete: bool`, `attempts: u8`, a map of `line_idx -> (confidence, Vec<(rel_start_ms, rel_end_ms)>)`, and normalized chorus templates.
- **Incremental Completion & Retry Cap:**
  - Written atomically (`write_file_atomic`) when a track finishes or switches if at least `>= 6` lines (or `>= 35%` of meaningful lines for short songs) passed `c >= 0.62`, OR when an active learning session ends on an already-started entry (incrementing `attempts` if the user listened to `>= 20s` of audible music).
  - On replay while `!complete && attempts < 3`, Role 3 warm-starts from the cached lines, continues learning unlearned lines (or replacing a cached line only if new confidence exceeds stored confidence by `>= 0.08`), and merges updates back to disk.
  - Marks `complete = true` permanently (so Role 3 stays `0% CPU` on all future plays) as soon as **either** learned coverage reaches `>= 80%` of eligible multi-word lines **or** `attempts >= 3` (preventing endless background capture on noisy tracks).
- **Loading & Invalidation:** Loaded automatically when `cfg.auto_sync_with_audio == true` and an eligible LRC track applies, upgrading `bubbles` and updating `compute_word_emphasis` (so held words also gain authentic prosodic emphasis!). Pruned at startup and every 6h alongside `lrc_cache` (90-day TTL, max 600 files). Cleared globally by `CMD_CLEAR_CACHE` and per-track on reset/refetch.
- **Promotion to Permanent `.lrc`:** Clicking the existing *"Lưu .lrc cố định"* button calls `export_warped_lrc` ([lrc.rs](file:///H:/Vibecode/Float_lyric/native/src/lrc.rs#L1703)), which automatically exports the DSP-learned word timestamps as standard Enhanced LRC (`[mm:ss.xx] <mm:ss.xx> word`) into `overrides/`.

---

## 8. Design Calls Made for Review

The following integration choices were settled in this spec so the builder does not have to guess (you may override any of these before approval):
1. **Auto-sync provenance & clean toggle-off (`clock.rs`):** Added `auto_sync_source` (`None | YoutubeCc | CrossProvider | AudioDsp`) to `LyricTimeMap` so toggling YouTube CC off never wipes an Audio DSP lock, toggling Audio DSP off cleanly reverts only DSP-sourced offsets + bypasses `dsp_word_cache`, and persisted `AudioDsp` locks warm-start in `±4s` mode on replay.
2. **Digital-silence mute guard & session-only DJ-drop anchors:** Pause Gate and Plain Break Freeze require audible non-vocal music (`RMS >= -55 dBFS`) so muting a player/tab never freezes or shifts lyrics; DJ-drop anchors are paired pre/post-drop and kept session-only (only cross-correlation-verified global offset locks persist to `native_config.json`).
3. **YouTube CC 2.5s startup grace window:** On YouTube with `auto_sync_with_cc` enabled, WASAPI capture waits up to `2.5s` for `cc_fetch_state` to settle, avoiding wasted COM open/teardown churn and badge flicker on videos that already have CC.
4. **Zero-CPU Kinetic FX rule:** When YT CC already aligned a native word-level (`TTML`/`YRC`/`KRC`) track, `fl-audio` stays parked at `0% CPU` rather than waking solely for Kinetic orb glow.
5. **Default-on config & cache housekeeping:** `auto_sync_with_audio` defaults to `true` (mirroring `auto_sync_with_cc`); `dsp_word_cache` uses the same 90-day TTL and 600-file LRU cap as `resolve_cache` / `lrc_cache`; mid-song micro-refinement uses `0.18s` hysteresis and continuous vocal holds cap at `45s`.

---

## 9. Verification Strategy

### Automated Unit Tests (`cargo test` — hardware-independent)
- `dsp_sync.rs`:
  - Synthetic centered harmonic vocal ($F_0 = 220\text{–}440\text{Hz}$ with 4Hz syllable envelope) vs stereo-panned broadband drums/noise/sub-bass → verifies `vocal_prob` separation (`>= 0.70` vocal vs `<= 0.25` drums/silence).
  - Mono track detection test → verifies Mid-Side mask bypasses cleanly when `L == R`.
  - Intro offset lock (`+14.2s` simulated MV intro) → verifies recovered offset within `±0.25s`.
  - Mid-song bound guard → verifies periodic repeated chorus never causes `> ±4.0s` jump.
  - Instrumental DJ-drop hold & release test → verifies lyric clock holds cleanly during 12s audible non-vocal dropout, pairs pre/post-drop session anchors cleanly, and **bypasses/releases on digital silence (`RMS < -55 dBFS`)** so muting never freezes or shifts lyrics.
  - Auto-sync provenance & toggle isolation test → verifies `auto_sync_source` separates `YoutubeCc` vs `AudioDsp` resets and warm-starts persisted `AudioDsp` maps in `±4s` mode.
  - Plain vocal-gated pacing test → verifies line 0 waits for vocal entry, pauses across a 6s audible instrumental break, and bypasses freezing when muted.
  - Milestone 2: syllable estimator tests (Vietnamese, CJK, English), monotonic DP alignment on synthetic syllable burst timings, repeated-chorus live propagation, incremental `dsp_word_cache` merging + `>= 80%` / `3-attempt` completion cap, and key invalidation when switching lyric candidates.
- `config.rs` / `bridge_http.rs`: serialization round-trip of `auto_sync_with_audio` (defaults to `true` for existing configs missing the key).

### Real-World Windows Verification (Milestone 1 Gate before Milestone 2)
- Spotify / YouTube (no CC) across Vietnamese Ballad, V-Pop, English Pop, and EDM/Vinahouse: confirm Process-Tree Loopback attaches cleanly, MV intro locks accurately, and simultaneous Discord voice / game audio causes zero interference.
- Confirm `0% CPU` when paused (`Task Manager` / idle state) and release binary size stays well under `~2.8 MB`.
- `cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings` passes cleanly.

---

## 10. Left to the Builder

- Exact internal struct layouts, fixed-capacity ring buffer lengths, and `mpsc` / `AtomicU32` channel plumbing between `fl-audio` and the Win32/UI loop.
- Exact FFT butterfly implementation details and fine tuning of feature fusion weights / smoothing alphas within the specified ranges during Milestone 1 testing.
- Exact Win32 COM wrapper helper organization inside `audio_capture.rs` (including RAII guards for COM init, event handles, and `IAudioClient` cleanup).
- Exact log messages (`logger::log_info` / `log_warn`) and exact toast suppression intervals to avoid UI spam.
