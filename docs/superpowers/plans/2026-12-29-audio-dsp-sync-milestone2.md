# Audio DSP Lyric Sync (Milestone 2) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver Milestone 2 of Float Lyric's 100% pure-Rust Audio DSP Sync engine: passive syllable-onset harvesting, multi-language syllable estimation (Vietnamese, CJK, English), Monotonic DP word-level alignment for line-only LRC tracks, live repeated-chorus propagation, and incremental disk caching in `%APPDATA%\FloatLyric\dsp_word_cache\` (with `>= 80%` / `3-attempt` zero-CPU completion cap and seamless Enhanced LRC export).

**Architecture:** Extends `native/src/dsp_sync.rs` (pure-Rust, Win32-free `SyllableWordLearner`, `estimate_word_syllables`, `DspWordCacheEntry`, and `apply_learned_line_to_lyrics`), adds a `WordLearnOnly` session mode to `native/src/audio_capture.rs` so Role 3 can passively learn LRC word timings even when YouTube CC owns the global offset, and wires warm-start loading, live bubble updates, incremental atomic disk persistence, toggle-off rollback, and cache pruning into `config.rs`, `lrc.rs`, `lyrics.rs`, `main.rs`, `window.rs`, and `state/*.rs`.

**Tech Stack:** Rust 2021, pure-Rust DSP (`onset_flux` from Milestone 1 `VocalFrontEnd`), `serde`/`serde_json`, existing atomic file helpers (`config::write_file_atomic`, `fnv1a_hex`, `prune_dir_entries`), `lrc::compute_word_emphasis` & `export_warped_lrc`.

**Spec:** [2026-12-29-audio-dsp-sync-design.md](file:///H:/Vibecode/Float_lyric/docs/superpowers/specs/2026-12-29-audio-dsp-sync-design.md) (§6.2 Role 3, §6.6 badges, §7.1–§7.5, §8, §9)

---

## Global Constraints

- **Zero AI & Zero New Crates:** 100% pure Rust; no new dependencies in `native/Cargo.toml`.
- **Resource Budget:** Release `float-lyric.exe` stays `<= 2.8 MB`, active RAM delta `<= 4 MB`, `0% CPU` when paused/hidden/fullscreen or once `dsp_word_cache` marks `complete == true`.
- **Non-Destructive Eligibility:** Runs ONLY on `LyricFormat::Lrc` without native word tags (`TTML`/`YRC`/`KRC`), without Enhanced LRC `<mm:ss.xx>` tags, and without `override`/`Plain`. Never writes to `%APPDATA%\FloatLyric\overrides\` unless user clicks *"Lưu .lrc cố định"*.
- **Strict Monotonicity Invariant:** Updating `bubbles` live or from cache must never violate `finalize_synced_lyrics` invariants (contiguous per-line slices `word_start_idx..word_end_idx`, strictly increasing `start_time` with `>= 0.045s` spacing, finite timestamps).
- **Build & Lint Gate:** Every task must pass `cargo test --manifest-path native/Cargo.toml` and `cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`.

## Review Focus

The 5 highest-risk failure modes implied by Milestone 2's spec, each pinned by explicit unit tests:

1. **Enhanced LRC (`<mm:ss.xx>`) misclassified as line-level LRC** → `lrc_has_enhanced_word_tags` must detect existing inline `<mm:ss.xx>` tags (while ignoring literal `<3` or HTML-like text) so Role 3 never overwrites real Enhanced LRC word timings (*Task 1*).
2. **Short/degenerate lines, zero detected onsets, or excessive melisma peaks** → `SyllableWordLearner` must never divide by zero, collapse a word to `< 0.045s`, push a word past `line.end_time`, or accept low-confidence noisy lines (`c < 0.62`) (*Task 2*).
3. **Chorus propagation onto short fillers (`"oh yeah"`) or mismatched-word-count / different-tempo lines** → `normalized_chorus_key` requires `>= 3` normalized tokens, identical word count, and duration within `±25%` before propagating (*Task 2*).
4. **Partial-listen thrashing & noisy tracks running capture forever** → `dsp_word_cache` must NOT increment `attempts` on brief `< 20s` skips, must merge higher-confidence lines (`new_conf >= old_conf + 0.08`) without discarding earlier learned lines, and must permanently set `complete = true` once `>= 80%` lines learned OR `attempts >= 3` (*Task 1*, *Task 4*).
5. **Toggle-off rollback, candidate switching, and live bubble mutation during active Kinetic/Karaoke rendering** → Switching candidate invalidates the cache key automatically; toggling `auto_sync_with_audio` OFF cleanly restores un-cached LRC bubbles without resetting a YT CC or manual `LyricTimeMap`; live updates never alter `bubbles.len()` or `word_start_idx..word_end_idx` (*Task 2*, *Task 4*).

---

## File Map

| File | Responsibility |
|---|---|
| `native/src/lrc.rs` | Add `lrc_has_enhanced_word_tags(&str) -> bool` and `apply_line_relative_word_timings(...)` preserving `SyncedLyrics` monotonicity & updating `compute_word_emphasis`. |
| `native/src/config.rs` | Add `dsp_word_cache_dir() -> PathBuf` and `prune_dsp_word_cache(max_age_days, max_files)`. |
| `native/src/dsp_sync.rs` | Add `estimate_word_syllables`, `normalized_chorus_key`, `LearnedLineWords`, `DspWordCacheEntry` (keying, load/save/merge/completion cap), and `SyllableWordLearner` (per-line onset harvesting + peak picker + Monotonic DP + confidence gate `>= 0.62`). |
| `native/src/audio_capture.rs` | Add `DspSessionMode` (`LiveAlignAndLearn`, `PlainPace`, `WordLearnOnly`), `DspSyncEvent::LineWordsLearned`, `learned_lines_snapshot` / audible duration tracking, and wire `SyllableWordLearner` inside `ActiveDspRuntime`. |
| `native/src/state/mod.rs`, `events.rs`, `menu_actions.rs`, `main.rs`, `lyrics.rs`, `window.rs` | Wire Role 3 into `evaluate_audio_dsp_decision`, warm-start `dsp_word_cache` on LRC load, live update + chorus propagation on `LineWordsLearned`, incremental flush on track change/stop/shutdown, toggle-off rollback, `CMD_CLEAR_CACHE` / reset cleanup, startup + 6h pruning, status badges, and diagnostics. |

---

### Task 1: Enhanced LRC Guard (`lrc.rs`), Syllable Estimator & `dsp_word_cache` Schema/Persistence (`config.rs`, `dsp_sync.rs`)

**Files:**
- Modify: `native/src/lrc.rs` (add `pub fn lrc_has_enhanced_word_tags(raw: &str) -> bool`)
- Modify: `native/src/config.rs` (add `pub fn dsp_word_cache_dir() -> PathBuf` and `pub fn prune_dsp_word_cache(max_age_days: u64, max_files: usize)`)
- Modify: `native/src/dsp_sync.rs` (add `estimate_word_syllables`, `normalized_chorus_key`, `CachedLineWords`, `DspWordCacheEntry`, `dsp_word_cache_key`, `load_dsp_word_cache_in`, `save_dsp_word_cache_in`, `delete_dsp_word_cache_in`)

**Interfaces:**
- Produces in `crate::lrc`:
  - `pub fn lrc_has_enhanced_word_tags(raw: &str) -> bool`
- Produces in `crate::config`:
  - `pub fn dsp_word_cache_dir() -> PathBuf`
  - `pub fn prune_dsp_word_cache(max_age_days: u64, max_files: usize)`
- Produces in `crate::dsp_sync`:
  - `pub fn estimate_word_syllables(word: &str, line_is_vietnamese: bool) -> usize`
  - `pub fn normalized_chorus_key(line_text: &str) -> Option<String>` (`None` when `< 3` tokens)
  - `#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct CachedLineWords { pub confidence: f32, pub words: Vec<(u32, u32)> }`
  - `#[derive(Debug, Clone, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct DspWordCacheEntry { pub version: u8, pub cached_at_unix: i64, pub complete: bool, pub attempts: u8, pub eligible_lines: usize, pub lines: HashMap<usize, CachedLineWords>, pub chorus_templates: HashMap<String, CachedLineWords> }`
  - `pub fn dsp_word_cache_key(video_id: &str, track_sig: &str, duration: f64, provider: &str, raw_lrc: &str) -> String`
  - `impl DspWordCacheEntry`:
    - `pub fn merge_session(&mut self, newly_learned: &[(usize, Option<String>, CachedLineWords)], audible_sec: f64, eligible_lines: usize) -> bool` (returns `true` if entry should be persisted; applies `>= 0.08` confidence upgrade margin, increments `attempts` iff `audible_sec >= 20.0`, sets `complete = true` iff coverage `>= 80%` OR `attempts >= 3`, persists iff `lines.len() >= 6` OR `>= 35%` of short songs OR existing entry updated OR `attempts` incremented on `audible_sec >= 20.0` so noisy 0-line tracks still hit the 3-attempt zero-CPU cap)
  - `pub fn load_dsp_word_cache_in(dir: &Path, key: &str) -> Option<DspWordCacheEntry>` (respects 90-day TTL & `version == 1`)
  - `pub fn save_dsp_word_cache_in(dir: &Path, key: &str, entry: &DspWordCacheEntry)` (atomic write via `write_file_atomic`)
  - `pub fn delete_dsp_word_cache_in(dir: &Path, key: &str)`

- [ ] **Step 1: Write failing tests in `lrc.rs` and `dsp_sync.rs`**

In `native/src/lrc.rs`:
- `test_lrc_has_enhanced_word_tags_distinguishes_elrc_from_plain_lrc_and_emoticons`:
  - Returns `true` for `"[00:10.00] <00:10.00>Hello <00:10.50>world"`.
  - Returns `false` for standard line-level LRC `"[00:10.00] I <3 you forever"`.

In `native/src/dsp_sync.rs`:
- `test_estimate_word_syllables_vietnamese_cjk_english`:
  - Vietnamese (`line_is_vietnamese = true`): `"thương"`, `"nghiêng"`, `"khúc"` → `1` each.
  - CJK: `"東京"` → `2`, `"ありがとう"` → `5`, `"사랑해"` → `3`.
  - English (`line_is_vietnamese = false`): `"love"` → `1`, `"table"` → `2`, `"beautiful"` → `3`, `"forever"` → `3`, `"sky"` → `1`, `"make"` → `1`.
- `test_normalized_chorus_key_rejects_short_fillers`:
  - `"Oh yeah"` → `None` (`< 3` tokens); `"Mình cùng đi qua bão giông"` → `Some("minh cung di qua bao giong")`.
- `test_dsp_word_cache_key_invalidates_on_candidate_switch_and_incremental_completion`:
  - Different `provider` or different `raw_lrc` yields a different key.
  - `merge_session` with 10/32 lines (`31%`, `>= 6` lines) and `audible_sec = 45.0` → returns `true`, `attempts == 1`, `complete == false`.
  - Brief skip (`audible_sec = 8.0`, 0 new lines) → does NOT increment `attempts`.
  - Merging existing line with `+0.03` confidence keeps old words; `+0.10` replaces old words.
  - Reaching `26/32` lines (`>= 80%`) OR reaching `attempts == 3` sets `complete = true`.
  - Round-trip `save_dsp_word_cache_in` + `load_dsp_word_cache_in` + `delete_dsp_word_cache_in` in temp dir.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cmd /c 'call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --manifest-path native/Cargo.toml test_estimate_word_syllables'`
Expected: FAIL to compile (`estimate_word_syllables` / `lrc_has_enhanced_word_tags` not defined).

- [ ] **Step 3: Implement `lrc_has_enhanced_word_tags`, `dsp_word_cache_dir`/`prune_dsp_word_cache`, syllable estimator, and cache persistence**

Pin spec §7.2 & §7.5 constants:
- `DSP_WORD_CACHE_VERSION = 1`, `DSP_WORD_CACHE_TTL_SECS = 90 * 24 * 3600`, `DSP_WORD_CACHE_MAX_ATTEMPTS = 3`, `DSP_WORD_CACHE_COMPLETE_PCT = 80`, `DSP_WORD_CACHE_MIN_LINES = 6`, `DSP_WORD_CACHE_SHORT_PCT = 35`, `DSP_WORD_CACHE_MIN_AUDIBLE_SEC = 20.0`, `DSP_WORD_CACHE_UPGRADE_MARGIN = 0.08`.
- `lrc_has_enhanced_word_tags` reuses existing `find_next_enhanced_tag` + `parse_mmss` on non-empty lines so `<3` or arbitrary `<text>` is never misclassified.

- [ ] **Step 4: Run tests and clippy**

Run: `cmd /c 'call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --manifest-path native/Cargo.toml lrc::tests && cargo test --manifest-path native/Cargo.toml dsp_sync::tests && cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings'`
Expected: PASS, 0 warnings.

- [ ] **Step 5: Commit**

```powershell
git add native/src/lrc.rs native/src/config.rs native/src/dsp_sync.rs
git commit -m "feat(dsp): add enhanced-LRC guard, multi-language syllable estimator, and dsp_word_cache persistence"
```

---

### Task 2: Onset Peak Picker, Monotonic DP Word Aligner & Live Chorus Propagator (`dsp_sync.rs`, `lrc.rs`)

**Files:**
- Modify: `native/src/lrc.rs` (add `pub fn apply_line_relative_word_timings(lines: &[SyncedLine], bubbles: &mut [LyricWordBubble], line_idx: usize, rel_words: &[(u32, u32)]) -> bool`)
- Modify: `native/src/dsp_sync.rs` (add `LearnedLineUpdate`, `SyllableWordLearner`, `propagate_learned_line_to_lyrics`)

**Interfaces:**
- Consumes from Task 1: `estimate_word_syllables`, `normalized_chorus_key`, `CachedLineWords`
- Produces in `crate::lrc`:
  - `pub fn apply_line_relative_word_timings(lines: &[SyncedLine], bubbles: &mut [LyricWordBubble], line_idx: usize, rel_words: &[(u32, u32)]) -> bool` (updates `start_time`/`end_time`/`emphasis` in place on `bubbles[line.word_start_idx..line.word_end_idx]` without changing `bubbles.len()`, strictly enforcing `>= 0.045s` monotonic step against both `bubbles[word_start_idx - 1]` and `bubbles[word_end_idx]` — rejecting without mutation if the slice cannot fit strictly monotonically — and recomputing `compute_word_emphasis` for the line)
- Produces in `crate::dsp_sync`:
  - `#[derive(Debug, Clone)] pub struct LearnedLineUpdate { pub line_idx: usize, pub chorus_key: Option<String>, pub timing: CachedLineWords }`
  - `pub struct SyllableWordLearner`
  - `impl SyllableWordLearner`:
    - `pub fn new(lines: Vec<SyncedLine>, words_per_line: Vec<Vec<String>>, already_learned: &HashMap<usize, f32>) -> Self`
    - `pub fn reset_active_line(&mut self)` (called on seek / mute / Pause Gate hold)
    - `pub fn push_frame(&mut self, frame: VocalFrame, mapped_lyric_t: f64, pause_gate_holding: bool) -> Option<LearnedLineUpdate>`
    - `pub fn eligible_line_count(&self) -> usize`
    - `pub fn audible_sec(&self) -> f64`
  - `pub fn propagate_learned_line_to_lyrics(lines: &[SyncedLine], bubbles: &mut [LyricWordBubble], update: &LearnedLineUpdate) -> Vec<usize>` (applies to `update.line_idx` and immediately propagates proportionally to future lines `j > line_idx` with matching `normalized_chorus_key`, matching word count, and duration within `±25%`)

- [ ] **Step 1: Write failing tests in `dsp_sync.rs` and `lrc.rs`**

In `native/src/dsp_sync.rs`:
- `test_syllable_word_learner_aligns_vietnamese_word_bursts_via_dp`:
  - Line `"Em đi qua phố cũ"` (5 Vietnamese words) spanning `10.0..14.0s`, with synthetic vocal onset flux peaks at irregular true sung timestamps `[10.06, 10.42, 11.18, 12.40, 13.10]` (note long held `"qua"` and quick `"Em đi"`).
  - Feed 50 Hz `VocalFrame`s from `9.5..14.5s` with `vocal_prob = 0.82` and strong `onset_flux` impulses at those 5 timestamps.
  - Assert `push_frame` emits `Some(LearnedLineUpdate)` with `confidence >= 0.62`, `words.len() == 5`, and each learned word start within `±0.12s` of the true onset timestamps `[0.06, 0.42, 1.18, 2.40, 3.10]`!
- `test_syllable_word_learner_rejects_noisy_low_vocal_line_and_handles_zero_onsets`:
  - Feed line with `vocal_prob = 0.15` (instrumental bleed) → returns `None`.
  - Feed line with `vocal_prob = 0.75` and completely flat `onset_flux = 0.0` → does not panic and returns `None` (`confidence < 0.62`).
  - Feed line interrupted mid-way by `pause_gate_holding = true` or `!is_audible_audio` → aborts line cleanly and returns `None`.
- `test_propagate_learned_line_upgrades_repeated_chorus_and_preserves_monotonicity`:
  - Build a 4-line `SyncedLyrics` (Line 0 = Chorus 1 `"Mình cùng đi qua bão giông"` 4.0s, Line 1 = Verse, Line 2 = Chorus 2 identical text 4.2s within `+5%`, Line 3 = identical text but 8.0s outside `±25%`).
  - Call `propagate_learned_line_to_lyrics` with learned timings for Line 0; assert Line 0 and Line 2 are updated, Line 3 is NOT propagated (`> 25%` duration mismatch), `bubbles` remain strictly monotonic (`start[i] >= start[i-1] + 0.045`), and `export_warped_lrc` serializes `<mm:ss.xx>` tags matching the learned offsets!

- [ ] **Step 2: Run tests to verify they fail**

Run: `cmd /c 'call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --manifest-path native/Cargo.toml test_syllable_word_learner'`
Expected: FAIL (`SyllableWordLearner` / `propagate_learned_line_to_lyrics` not defined).

- [ ] **Step 3: Implement `apply_line_relative_word_timings` in `lrc.rs` and `SyllableWordLearner` + `propagate_learned_line_to_lyrics` in `dsp_sync.rs`**

Pin spec §7.3–§7.4 algorithm:
- Peak picker: local max (`flux[i] >= flux[i-1] && flux[i] > flux[i+1]`), `vocal_prob >= 0.30`, `flux[i] > (median + 1.25 * MAD).max(0.015)`, non-maximum suppression within `90ms` (5 hops) keeping stronger peak.
- Monotonic DP over $M$ words (`M >= 2`, capped `<= 32` words per line):
  - Candidate times for word `i`: all detected peaks within `[exp_t[i] - 0.90s, exp_t[i] + 0.90s]` (plus `exp_t[i]` itself as a penalized fallback slot so DP always finds a valid monotonic path).
  - Transition constraints: `t[i] - t[i-1] >= (0.08 * syll[i-1]).max(0.07)` and `<= 2.6` (relaxed for final word).
  - Objective minimizes `sum_i (|t[i] - exp_t[i]| / line_span) * 0.9 + fallback_penalty(0.45 if not peak) - peak_strength_bonus(0.28 * norm_peak_flux)`.
  - Confidence `c = (0.45 * peak_hit_ratio + 0.35 * mean_vocal_prob + 0.20 * (1.0 - mean_norm_residual)).clamp(0.0, 1.0)`.
  - Gate: emit `Some(LearnedLineUpdate)` iff `c >= 0.62` and `c >= prev_best_conf + 0.08` (or not yet learned).

- [ ] **Step 4: Run tests and clippy**

Run: `cmd /c 'call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --manifest-path native/Cargo.toml dsp_sync::tests && cargo test --manifest-path native/Cargo.toml lrc::tests && cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings'`
Expected: PASS, 0 warnings.

- [ ] **Step 5: Commit**

```powershell
git add native/src/lrc.rs native/src/dsp_sync.rs
git commit -m "feat(dsp): add SyllableWordLearner monotonic DP aligner and live repeated-chorus propagation"
```

---

### Task 3: Wire `SyllableWordLearner` & `WordLearnOnly` Role into `fl-audio` (`audio_capture.rs`)

**Files:**
- Modify: `native/src/audio_capture.rs` (add `DspSessionMode`, extend `DspTrackSession`, add `DspSyncEvent::LineWordsLearned`, run `SyllableWordLearner` inside `ActiveDspRuntime` for both `LiveAlignAndLearn` and `WordLearnOnly` modes)
- Modify: `native/src/state/mod.rs` & `native/src/state/events.rs` (minimal stub compile update for new `DspTrackSession` fields & `DspSyncEvent::LineWordsLearned` arm, fully wired in Task 4)

**Interfaces:**
- Consumes from Task 2: `SyllableWordLearner`, `LearnedLineUpdate`
- Produces in `crate::audio_capture`:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum DspSessionMode { LiveAlignOnly, LiveAlignAndLearn, PlainPace, WordLearnOnly }`
  - `DspTrackSession`: add `pub mode: DspSessionMode`, `pub lyric_rate: f64`, `pub anchors: Vec<crate::clock::TimeAnchor>`, `pub words_per_line: Vec<Vec<String>>`, `pub learned_confidences: HashMap<usize, f32>` (removing redundant `is_plain: bool` in favor of `mode`!)
  - `DspSyncEvent`: add `LineWordsLearned { track_gen: u64, update: LearnedLineUpdate, audible_sec: f64 }` and `AudibleProgress { track_gen: u64, audible_sec: f64 }` (emitted once when crossing `20.0s` so `AppState` knows whether an attempt counts even if 0 new lines passed confidence!)

- [ ] **Step 1: Write failing test in `native/src/audio_capture.rs`**

Add `test_word_learn_only_mode_never_emits_lock_updated_and_learns_lines`:
- Construct `ActiveDspRuntime` with `DspSessionMode::WordLearnOnly` (simulating a YouTube track where YT CC already locked `offset = -3.0s`), feed synthetic frames with a vocal line and clear onset peaks, assert `aligner.is_none()` (never emits `LockUpdated` or `PauseGate`) while `learner.is_some()` and emits `LineWordsLearned`!

- [ ] **Step 2: Run test to verify it fails**

Run: `cmd /c 'call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --manifest-path native/Cargo.toml test_word_learn_only_mode'`
Expected: FAIL (`DspSessionMode` not defined).

- [ ] **Step 3: Implement `DspSessionMode` and `SyllableWordLearner` inside `ActiveDspRuntime`**

- In `ActiveDspRuntime::new`:
  - Initialize `session_time_map` with `offset_ms`, `lyric_rate`, and `anchors` from `DspTrackSession` (so `WordLearnOnly` maps `frame.media_t` accurately through YT CC's full piecewise `LyricTimeMap`!).
  - Instantiate `aligner` only for `LiveAlignOnly | LiveAlignAndLearn`.
  - Instantiate `plain_pacer` only for `PlainPace`.
  - Instantiate `word_learner: Option<SyllableWordLearner>` for `LiveAlignAndLearn | WordLearnOnly`.
- In `ActiveDspRuntime::process_pcm_chunk`:
  - When `LiveDspAligner` emits an offset change with `|delta| > 0.15s`, call `word_learner.reset_active_line()` so no line straddles an offset jump.
  - Feed `word_learner.push_frame(frame, mapped_lyric_t, self.pause_gate.active_hold_lyric_sec().is_some())` when `(mode == WordLearnOnly || aligner_is_aligned)`, emitting `DspSyncEvent::LineWordsLearned` on accept and one-shot `DspSyncEvent::AudibleProgress` once `audible_sec >= 20.0`.
- Note for Task 3 compile hygiene: keep existing `state::tests` passing by passing `mode: if role_plain { DspSessionMode::PlainPace } else { DspSessionMode::LiveAlignOnly }` in `state/mod.rs` until Task 4 switches `DspRunDecision` to `DspSessionMode`.
- In `ActiveDspRuntime::sync_clock`:
  - On large jump/seek, call `word_learner.reset_active_line()`.

- [ ] **Step 4: Run tests and clippy**

Run: `cmd /c 'call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --manifest-path native/Cargo.toml && cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings'`
Expected: PASS, 0 warnings.

- [ ] **Step 5: Commit**

```powershell
git add native/src/audio_capture.rs native/src/state/mod.rs native/src/state/events.rs
git commit -m "feat(audio): run passive SyllableWordLearner in fl-audio with WordLearnOnly mode"
```

---

### Task 4: `AppState` Lifecycle, Warm-Start `dsp_word_cache`, Incremental Flush, Toggle-Off Rollback & Pruning

**Files:**
- Modify: `native/src/main.rs` (add `prune_dsp_word_cache(90, 600)` at startup; initialize new `AppState` word-cache fields)
- Modify: `native/src/lyrics.rs` (add `prune_dsp_word_cache(90, 600)` to periodic 6h prune)
- Modify: `native/src/window.rs` (`WM_DESTROY` calls `app.flush_dsp_word_cache()` before `audio_ctrl.shutdown()`)
- Modify: `native/src/state/mod.rs` (extend `DspRunInput`/`DspRunDecision` for Role 3 `want_word_learn` + `word_cache_complete`, warm-start `apply_dsp_word_cache_if_eligible`, `flush_dsp_word_cache`, live `LineWordsLearned` application + chorus propagation, toggle-off LRC bubble rollback, status badges `"🎧 DSP: học từng từ (X/Y câu)"` / `"🎧 DSP: từng từ (cache)"`, diagnostics count)
- Modify: `native/src/state/events.rs` (handle `LineWordsLearned` & `AudibleProgress`, flush cache before track switch, warm-start cache when online lyrics load)
- Modify: `native/src/state/menu_actions.rs` (`CMD_CLEAR_CACHE` also wipes `dsp_word_cache_dir()`; `CMD_REMIX_CLEAR_ANCHORS` & `CMD_REFETCH_LYRICS` delete current track's `dsp_word_cache` entry)

**Interfaces:**
- Consumes from Tasks 1–3: `lrc_has_enhanced_word_tags`, `dsp_word_cache_dir`, `prune_dsp_word_cache`, `dsp_word_cache_key`, `DspWordCacheEntry`, `load_dsp_word_cache_in`, `save_dsp_word_cache_in`, `delete_dsp_word_cache_in`, `propagate_learned_line_to_lyrics`, `DspSessionMode`

- [ ] **Step 1: Write failing unit tests in `native/src/state/mod.rs`**

Add unit tests pinning Role 3 arbitration & badges:
- `test_should_run_audio_dsp_runs_word_learn_only_under_yt_cc_until_cache_complete`:
  - Synced line-level LRC (`can_learn_words = true`, `word_cache_complete = false`) with `auto_sync_source == YoutubeCc` → returns `DspRunDecision::Run { mode: DspSessionMode::WordLearnOnly, .. }`!
  - Same track once `word_cache_complete = true` → returns `DspRunDecision::Stop` (`0% CPU`)!
  - Native word-level format (`can_learn_words = false`, e.g., TTML/YRC/KRC/Enhanced LRC) with `YoutubeCc` → returns `DspRunDecision::Stop` (`0% CPU`)!
  - Synced line-level LRC without YT CC (`auto_sync_source == None`) with `word_cache_complete = false` → returns `LiveAlignAndLearn`; with `word_cache_complete = true` → returns `LiveAlignOnly`!

- [ ] **Step 2: Run test to verify it fails**

Run: `cmd /c 'call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --manifest-path native/Cargo.toml test_should_run_audio_dsp_runs_word_learn_only'`
Expected: FAIL (`can_learn_words` / `WordLearnOnly` not yet in `DspRunInput`/`DspRunDecision`).

- [ ] **Step 3: Implement full Milestone 2 `AppState` lifecycle, cache warm-start, incremental flush & rollback**

Pin exact spec behaviors (§6.2 Role 3, §6.6, §7.1–§7.5):
- Eligibility helper `active_candidate_can_learn_words(&self) -> bool`: `active_cand.format == LyricFormat::Lrc && !active_cand.is_plain && active_cand.provider != "override" && !self.has_manual_override && !lrc_has_enhanced_word_tags(&active_cand.raw_lrc)`.
- Warm-start on lyrics load (`apply_online_candidate` and `events.rs` lyrics-ready): when `self.cfg.auto_sync_with_audio && self.active_candidate_can_learn_words()`, compute `key = dsp_word_cache_key(...)`, load `DspWordCacheEntry` if present, apply every cached line + matching `chorus_templates` via `apply_line_relative_word_timings`, record `dsp_word_cache_complete = entry.complete`, `dsp_learned_from_cache = !entry.lines.is_empty()`, and refresh `sync_status_badge`.
- Live update on `DspSyncEvent::LineWordsLearned`: call `propagate_learned_line_to_lyrics(&self.lines, &mut self.bubbles, &update)`, buffer `(line_idx, chorus_key, timing)` into `self.dsp_session_learned_words`, update `sync_status_badge` to `"🎧 DSP: học từng từ (X/Y câu)"` when `dsp_can_own_status_badge` allows.
- Incremental flush (`flush_dsp_word_cache`): called before `reset_track_lyric_state`, `clear_stopped_playback`, `select_candidate_by_index`, `set_auto_sync_with_audio(false)`, and `WM_DESTROY`. Tracks `dsp_word_attempt_recorded: bool` per active track session so repeated flushes (pause → switch → exit) NEVER double-count `attempts`! Loads existing entry (if any), calls `entry.merge_session(...)`, saves atomically if `merge_session` returns `true`, updates `dsp_word_cache_complete`, and clears session buffers.
- Toggle-off / Toggle-on symmetry (`set_auto_sync_with_audio`):
  - `false`: flushes any learned progress before stopping, then if `self.dsp_applied_word_timings` is `true`, cleanly re-parses the active candidate (`parse_any_lyrics`) to restore un-cached LRC bubbles & invalidates renderer word cache without altering a `YoutubeCc` or manual `LyricTimeMap`!
  - `true`: immediately re-runs `apply_dsp_word_cache_if_eligible()` so cached word timings restore right away alongside `refresh_audio_dsp_state()`.
- `CMD_CLEAR_CACHE` includes `dsp_word_cache_dir()` alongside `cache_dir()` and `resolve_cache_dir()`.
- `clear_time_anchors(true)` (covers both tray `CMD_REMIX_CLEAR_ANCHORS` and popup `"reset_time_map"`) & `CMD_REFETCH_LYRICS` delete the current track's `dsp_word_cache` entry so user can force clean re-learning.
- Status badges & session key: `session_key` includes `mode` (so YT CC completing mid-song transitions `LiveAlignAndLearn → WordLearnOnly` cleanly with YT CC's `LyricTimeMap`); `update_dsp_status_badge` shows `"🎧 DSP: học từng từ (X/Y câu)"` during active learning or `"🎧 DSP: từng từ (cache)"` when cached word timings are active, while `dsp_can_own_status_badge` continues protecting active YT CC badges.

- [ ] **Step 4: Run full test suite and clippy**

Run: `cmd /c 'call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --manifest-path native/Cargo.toml && cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings'`
Expected: PASS, 0 warnings.

- [ ] **Step 5: Commit**

```powershell
git add native/src/main.rs native/src/lyrics.rs native/src/window.rs native/src/state/mod.rs native/src/state/events.rs native/src/state/menu_actions.rs
git commit -m "feat(state): integrate Milestone 2 passive word learning, dsp_word_cache warm-start, and rollback"
```

---

### Task 5: End-to-End Enhanced LRC Export Roundtrip, Warning Cleanup & Full Release Verification

**Files:**
- Modify: `native/src/dsp_sync.rs` & `native/src/audio_capture.rs` (remove file-wide `#![allow(dead_code)]`, replacing with narrow targeted attributes only if strictly needed)
- Test: `native/src/dsp_sync.rs` (end-to-end test: line-level LRC → `SyllableWordLearner` → `propagate_learned_line_to_lyrics` → `export_warped_lrc` → `lrc_has_enhanced_word_tags == true` → `parse_lrc_full` preserves exact learned word timestamps!)

**Interfaces:**
- Verifies end-to-end contract across `lrc.rs`, `dsp_sync.rs`, `config.rs`, `audio_capture.rs`, and `state/*`.

- [ ] **Step 1: Write failing/end-to-end roundtrip test `test_milestone2_e2e_learn_propagate_cache_and_export_enhanced_lrc`**

Verify:
1. Standard line-level Vietnamese LRC passes `!lrc_has_enhanced_word_tags`.
2. `SyllableWordLearner` learns Chorus 1 word timings from synthetic vocal bursts.
3. `propagate_learned_line_to_lyrics` updates Chorus 1 + Chorus 2.
4. `export_warped_lrc` outputs Enhanced LRC where `lrc_has_enhanced_word_tags(&exported) == true`, and re-parsing with `parse_lrc_full` recovers the exact learned word timestamps!

- [ ] **Step 2: Tighten `#![allow(dead_code)]` in `dsp_sync.rs` & `audio_capture.rs`**

Remove blanket `#![allow(dead_code)]` so Rust's dead-code lint protects both modules permanently going forward (keeping only narrow `#[allow(dead_code)]` if any intentionally retained helper exists).

- [ ] **Step 3: Run complete verification suite + release binary size check**

Run:
```powershell
cmd /c 'call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cargo test --manifest-path native/Cargo.toml && cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings && cargo build --release --manifest-path native/Cargo.toml'
(Get-Item native\target\release\float-lyric.exe).Length / 1MB
```
Expected:
- All unit tests PASS (0 failed).
- `clippy --all-targets -- -D warnings` PASS (0 warnings).
- `float-lyric.exe` builds cleanly and remains `<= 2.8 MB`.

- [ ] **Step 4: Commit**

```powershell
git add native/src/dsp_sync.rs native/src/audio_capture.rs
git commit -m "test(dsp): add Milestone 2 E2E Enhanced LRC roundtrip test and remove blanket dead_code allows"
```
