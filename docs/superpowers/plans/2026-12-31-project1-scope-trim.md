# Project 1: Scope Trim (Level 2) & Core State Decomposition Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Remove non-core subsystems (TTS Web Reader, AI Song ID / Vision OCR / AI Tracklist / DPAPI, hand-rolled ZIP/SHA-256 self-updater), slim the duplicated Win32 Tray Menu, decompose the 129-field `AppState` into 5 bounded sub-structs, and split the 1,021-line event loop into per-source handlers without regressing core lyrics, YouTube CC, or overlay rendering.

**Architecture:** Execute the cleanup in six independently compilable and testable vertical slices: (1) slim `updater.rs` to GitHub check-and-open-release, (2) strip Stage C AI/Vision/DPAPI across Rust core & HTTP bridge while preserving serde backward compatibility, (3) strip Rust `tts:` branches and slim the Win32 Tray Menu while retaining desktop-only SMTC filtering and conditional Tap-Sync undo, (4) extract 5 cohesive `AppState` sub-structs (`state/types.rs`) and split `process_incoming_events` into 8 priority-ordered drain methods, (5) delete the TTS reader and AI/1-click-update UI from `youtube-extension/` converting the popup to 3 tabs, and (6) sync `README.md` / packaging copy and run full release verification.

**Tech Stack:** Rust (edition 2021, `windows = "0.58"`, `tokio`, `reqwest`, `serde`, `serde_json`, `base64`, `miniz_oxide`, `roxmltree`), Chrome/Edge Manifest V3 vanilla JS/HTML/CSS (`youtube-extension/`), Windows PowerShell 5.1.

**Spec:** [2026-12-31-project1-scope-trim-design.md](../specs/2026-12-31-project1-scope-trim-design.md)

## Global Constraints

- Platform: Windows 10/11 (`stable-x86_64-pc-windows-msvc`), Rust edition 2021.
- Dependencies: Add zero new crates to `native/Cargo.toml`; retain `base64` and `miniz_oxide` (required by `kugou.rs`, `qqmusic.rs`, `lrc.rs`); remove `Win32_Security` and `Win32_Security_Cryptography` features from `windows`.
- Backward compatibility: Existing v0.5.0 `%APPDATA%\FloatLyric\native_config.json` and disk caches (`lrc_cache/`, `resolve_cache/`, `dsp_word_cache/`) containing removed fields (`ai_*`, `ai_tried`, etc.) must deserialize without error or data loss (`#[serde(default)]`, no `deny_unknown_fields`).
- HTTP Bridge security: Preserve strict `Host`, `Origin`, `Content-Type`, duplicate-header, and `Transfer-Encoding` validation on all remaining endpoints (`/health`, `/state`, `/update`, `/control`, `/diagnostics`).
- Extension: Manifest V3, `minimum_chrome_version: "111"`, zero build step (`Load unpacked` compatible), `permissions: ["storage", "activeTab", "scripting"]`, `host_permissions: ["http://127.0.0.1:18973/*", "https://www.youtube.com/*", "https://music.youtube.com/*"]`, no `optional_host_permissions`, no `commands`.
- Quality gates: `cargo test --manifest-path native/Cargo.toml` passes, `cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings` passes with 0 warnings, `cargo build --release --manifest-path native/Cargo.toml` succeeds, `node --check` passes on every `.js` file in `youtube-extension/`.
- No dead `#[allow(dead_code)]` silencers left behind to hide removed features.

## Review Focus

- **Legacy v0.5.0 `native_config.json` with DPAPI `ai_*` fields:** Loading an upgraded user's config file must ignore removed AI keys cleanly, preserve all retained offsets/corner/theme/`track_time_maps`, and write a clean config on next save (pinned in Task 2).
- **Legacy v0.5.0 `lrc_cache/*.json` with `aiTried`/`aiReason`/`aiOcrText`/`resolvedKeywords`:** Cached lyrics on disk must still deserialize as cache hits instead of failing JSON parse and thrashing online providers (pinned in Task 2).
- **Unreloaded older browser extension posting legacy AI fields or hitting removed `/ai-*` routes:** `POST /update` carrying extra `thumbnailUrl`/`videoFrameJpeg`/`chapters`/`localTracklist` keys must still succeed `200 OK`, while `POST /ai-tracklist` and `POST /ai-models` must return `404` cleanly (pinned in Task 2).
- **Desktop-only user (no Extension) accidentally pressing `Ctrl+Alt+T` Tap-Sync:** Slim Tray Menu must show conditional `CMD_REMIX_CLEAR_ANCHORS` whenever `anchors_count > 0 || (lyric_rate - 1.0).abs() >= 0.01` and restore `1.00x / 0.00s` (pinned in Task 3).
- **Orphaned `document.getElementById(...)` references in vanilla JS `popup.js` after deleting Reader/AI/1-Click-Update HTML:** Every `getElementById` lookup in `popup.js` must match an existing `id` in `popup.html` so opening the 3-tab popup cannot throw a null-dereference error (pinned in Task 5).

---

### Task 1: Slim `updater.rs` to Check-and-Open-Release

**Files:**
- Modify: `native/src/updater.rs`
- Modify: `native/src/main.rs:85-130, 415-430`
- Modify: `native/src/menu.rs:70-130`
- Modify: `native/src/state/mod.rs:2307-2375`
- Modify: `native/src/state/events.rs:168-238`
- Modify: `native/src/state/menu_actions.rs:455-465`
- Modify: `native/src/state/remote.rs:635-650`
- Modify: `native/src/bridge_http.rs:444-496`

**Interfaces:**
- Consumes: `crate::providers::resolver::read_response_text_bounded`, `crate::window::WindowAction::OpenShell`
- Produces:
  - `updater::ReleaseInfo { pub version: String, pub tag_name: String, pub html_url: String, pub notes: String }`
  - `updater::UpdateStage { Idle, Checking, UpToDate, Available, Error }`
  - `updater::UpdateStatus { pub stage: UpdateStage, pub current_version: String, pub latest_version: Option<String>, pub release_url: Option<String>, pub release_notes: String, pub message: String }`
  - `updater::UpdateEvent::CheckDone(Result<Option<ReleaseInfo>, String>)`
  - `updater::is_allowed_release_page_url(url: &str) -> bool`
  - `updater::parse_github_release_json(json_str: &str, current_version: &str) -> Option<ReleaseInfo>`
  - `updater::check_latest_release() -> Result<Option<ReleaseInfo>, String>`
  - `menu::CMD_OPEN_RELEASE: usize` (replaces `CMD_INSTALL_UPDATE`)
  - `AppState::open_release_page(&mut self) -> Vec<WindowAction>` (replaces `trigger_update_install`)

- [ ] **Step 1: Write unit tests for the slimmed `updater.rs` API**

Replace the old ZIP/SHA-256/rollback tests in `native/src/updater.rs`'s `#[cfg(test)] mod tests` with tests pinning the slimmed contract:
```rust
#[test]
fn test_is_allowed_release_page_url_strict_allowlist() {
    assert!(is_allowed_release_page_url("https://github.com/AcAndie/Float_Lyric/releases/tag/v0.6.0"));
    assert!(is_allowed_release_page_url("https://github.com/AcAndie/Float_Lyric/releases/latest"));
    assert!(!is_allowed_release_page_url("http://github.com/AcAndie/Float_Lyric/releases/latest"));
    assert!(!is_allowed_release_page_url("https://evil.example/AcAndie/Float_Lyric/releases/latest"));
    assert!(!is_allowed_release_page_url("https://user:pass@github.com/AcAndie/Float_Lyric/releases/latest"));
    assert!(!is_allowed_release_page_url("https://github.com:8443/AcAndie/Float_Lyric/releases/latest"));
    assert!(!is_allowed_release_page_url("https://github.com/AcAndie/Float_Lyric/releases/../evil"));
}

#[test]
fn test_parse_github_release_json_sanitizes_html_url_and_skips_prerelease() {
    let draft = r#"{"tag_name":"v9.9.9","draft":true,"prerelease":false,"html_url":"https://github.com/AcAndie/Float_Lyric/releases/tag/v9.9.9","body":"notes"}"#;
    assert!(parse_github_release_json(draft, "0.5.0").is_none());

    let bad_url = r#"{"tag_name":"v0.6.0","draft":false,"prerelease":false,"html_url":"https://evil.example/phish","body":"Line 1\nLine 2"}"#;
    let rel = parse_github_release_json(bad_url, "0.5.0").expect("newer release parsed");
    assert_eq!(rel.version, "0.6.0");
    assert_eq!(rel.html_url, "https://github.com/AcAndie/Float_Lyric/releases/latest");
    assert_eq!(rel.notes, "Line 1\nLine 2");
}
```
Keep `test_semver_comparison_and_github_release_parsing` updated to assert the simplified `ReleaseInfo` fields (no `asset_name`, `download_url`, `is_zip`, `sha256_url`).

- [ ] **Step 2: Run updater tests to verify they fail against the current code**

Run: `cargo test --manifest-path native/Cargo.toml updater::tests`
Expected: FAIL because `is_allowed_release_page_url` is not defined and `ReleaseInfo` still requires assets.

- [ ] **Step 3: Implement slim `updater.rs` and update all callers**

- In `native/src/updater.rs`:
  - Remove `MAX_DOWNLOAD_BYTES`, `MAX_ZIP_*`, `MIN_EXE_BYTES`, `GhAsset`, `sha256_hex`, `parse_sha256sums_for_asset`, `verify_payload_sha256`, `crc32_ieee`, `read_u16_le`, `read_u32_le`, `ExtractedZipEntry`, `sanitize_zip_entry_path`, `extract_zip_entries`, `build_download_client`, `download_and_install_release`, `write_file_atomic`, `classify_release_entry`, `rollback_exe_swap`, `apply_extension_files_in_place_with_rollback`, `rollback_in_place_ext`, `cleanup_old_exe_on_startup`, `old_exe_path`, `new_exe_path`, `failed_exe_path`, `is_current_exe_dir_writable`, `is_allowed_release_asset_url`, `is_allowed_download_url`, `InstallOutcome`, `UpdateEvent::InstallDone`, `UpdateStage::Downloading`, `UpdateStage::ReadyToRestart`.
  - Implement `is_allowed_release_page_url(url: &str) -> bool` requiring `https://`, no userinfo, port 443/default, no `..`/`%2e`/`%2f`/`%5c` path traversal, `host == "github.com"`, and `path_lower.starts_with("/acandie/float_lyric/releases/")`.
  - Simplify `parse_github_release_json` so it does NOT require assets; validate `html_url` with `is_allowed_release_page_url`, falling back to `format!("https://github.com/{GITHUB_REPO}/releases/latest")`.
  - Simplify `UpdateStatus::initial()` (drop `extension_updated` and `can_self_update`).
- In `native/src/main.rs`: remove `--relaunch` retry loop (single attempt `CreateMutexW` check + `WM_SHOW_EXISTING` handoff) and remove `updater::cleanup_old_exe_on_startup()`.
- In `native/src/menu.rs` & `native/src/state/menu_actions.rs`: rename `CMD_INSTALL_UPDATE` to `CMD_OPEN_RELEASE` with label `"⬆ Có bản mới v{latest} — Mở trang tải"`, calling `self.open_release_page()`.
- In `native/src/state/mod.rs`: replace `trigger_update_install` with `pub fn open_release_page(&mut self) -> Vec<WindowAction>` that opens validated `pending_release.html_url` (or fallback `releases/latest`) via `WindowAction::OpenShell`, or triggers `trigger_update_check(true)` if no release is cached. Remove `Downloading`/`ReadyToRestart` checks from `trigger_update_check`.
- In `native/src/state/events.rs`: remove `UpdateEvent::InstallDone` arm and `can_self_update` assignment in `UpdateEvent::CheckDone`.
- In `native/src/state/remote.rs` & `native/src/bridge_http.rs`: replace `"install_update"` control action with `"open_release"` calling `self.open_release_page()`, and require extension origin for `"open_release"` in `requires_extension_origin_for_control` (update matching test in `bridge_http.rs`).

- [ ] **Step 4: Run full Rust test suite and Clippy**

Run: `cargo test --manifest-path native/Cargo.toml; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: All tests PASS, Clippy exits 0 with zero warnings.

- [ ] **Step 5: Commit**

Run:
```powershell
git add native/src/updater.rs native/src/main.rs native/src/menu.rs native/src/state/mod.rs native/src/state/events.rs native/src/state/menu_actions.rs native/src/state/remote.rs native/src/bridge_http.rs
git commit -m "refactor(updater): slim self-updater to GitHub check and open-release"
```

---

### Task 2: Remove AI Song ID, Vision OCR, AI Tracklist & DPAPI from Rust Core

**Files:**
- Modify: `native/Cargo.toml`
- Modify: `native/src/config.rs`
- Modify: `native/src/providers/metadata.rs`
- Modify: `native/src/providers/resolver.rs`
- Modify: `native/src/lyrics.rs`
- Modify: `native/src/bridge_http.rs`
- Modify: `native/src/main.rs`
- Modify: `native/src/state/mod.rs`
- Modify: `native/src/state/events.rs`
- Modify: `native/src/state/remote.rs`

**Interfaces:**
- Consumes: Stage A (`providers::resolver::resolve_local`), Stage B (`providers::resolver::resolve_local_and_catalog`), `providers::resolver::read_response_text_bounded`
- Produces:
  - `AppConfig` without `ai_*` fields (still `#[serde(default)]`, ignores legacy keys)
  - `TrackContext` without `chapters`, `local_tracklist`, `preferred_language`, `preferred_iso_lang`, `preferred_providers`, `search_keywords`, `thumbnail_url`, `video_frame_jpeg`, `caption_excerpt`
  - `ResolvedTrack` without `search_keywords`, `ai_reason`, `ai_ocr_text`, `ai_directed`, `is_non_music`
  - `LyricsFetcher::match_track_with_context(&self, ctx: TrackContext, bypass_cache: bool, pcfg: ProviderConfig) -> MatchOutcome`
  - `BridgeDeps { pub tx, pub control_tx, pub diag_tx, pub active_caption_video, pub preferred_cc_lang, pub on_bind_failed }` (no `fetcher`, no `ai_config`)
  - `bridge_http::build_update_response_json(has_captions: bool, preferred_cc_lang: Option<&str>) -> String` (no `allowVideoFrame`)
  - `AppState::trigger_async_lyrics_lookup(&mut self, ctx: TrackContext, bypass_cache: bool)` (no `force_ai`)

- [ ] **Step 1: Add the 3 backward-compatibility & route-removal tests (Review Focus #1, #2, #3)**

Add these failing tests first:
1. In `native/src/config.rs` (`mod tests`):
```rust
#[test]
fn test_legacy_v050_config_with_ai_dpapi_fields_loads_cleanly() {
    let legacy_json = r#"{
        "corner": "top-left",
        "bubble_scale": 1.15,
        "ai_provider": "gemini",
        "ai_api_key": "dpapi:QUFBQUFB",
        "ai_model": "gemini-2.5-flash-lite",
        "ai_base_url": "https://api.openai.com/v1",
        "ai_auto_verify": true,
        "ai_send_images": true
    }"#;
    let cfg: AppConfig = serde_json::from_str(legacy_json).expect("legacy v0.5.0 config must deserialize");
    assert_eq!(cfg.corner, "top-left");
    assert!((cfg.bubble_scale - 1.15).abs() < 0.001);
    let saved = serde_json::to_string(&cfg).unwrap();
    assert!(!saved.contains("ai_provider"));
    assert!(!saved.contains("ai_api_key"));
}
```
2. In `native/src/lyrics.rs` (`mod tests`):
```rust
#[test]
fn test_legacy_lrc_cache_with_ai_fields_deserializes_cleanly() {
    let legacy = r#"{
        "cachedAtUnix": 2000000000,
        "notFound": false,
        "aiTried": true,
        "matched": {
            "rawLrc": "[00:01.00]Hello world",
            "duration": 180.0,
            "provider": "lrclib_exact",
            "resolvedKeywords": ["hello world"],
            "aiReason": "legacy",
            "aiOcrText": "legacy"
        },
        "candidates": []
    }"#;
    let entry: DiskCacheEntry = serde_json::from_str(legacy).expect("legacy lrc_cache must deserialize");
    assert_eq!(entry.matched.as_ref().unwrap().provider, "lrclib_exact");
}
```
3. In `native/src/bridge_http.rs` (`mod tests`):
```rust
#[test]
fn test_removed_ai_routes_return_404_and_update_ignores_legacy_ai_fields() {
    let req_tracklist = "POST /ai-tracklist HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n";
    assert!(matches!(validate_http_headers(req_tracklist), RequestValidation::Reject { status: 404, .. }));
    let req_models = "POST /ai-models HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n";
    assert!(matches!(validate_http_headers(req_models), RequestValidation::Reject { status: 404, .. }));
    let legacy_pkt = r#"{"videoId":"dQw4w9WgXcQ","title":"Song","thumbnailUrl":"https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg","videoFrameJpeg":"data:image/jpeg;base64,AAAA","chapters":[],"localTracklist":[]}"#;
    let parsed: ExtensionMediaPacket = serde_json::from_str(legacy_pkt).expect("legacy /update payload must parse");
    assert_eq!(parsed.video_id, "dQw4w9WgXcQ");
}
```

- [ ] **Step 2: Run targeted tests to verify they fail**

Run: `cargo test --manifest-path native/Cargo.toml test_legacy_v050_config; cargo test --manifest-path native/Cargo.toml test_removed_ai_routes`
Expected: FAIL (`saved.contains("ai_provider")` is true; `/ai-tracklist` returns `AiTracklist` instead of `404`).

- [ ] **Step 3: Strip AI, Vision OCR, AI Tracklist & DPAPI across Rust core**

- `native/Cargo.toml`: remove `"Win32_Security"` and `"Win32_Security_Cryptography"` from `windows.features`.
- `native/src/config.rs`: remove `AiProvider`, `AiConfig`, `is_local_ai_url`, `DPAPI_PREFIX`, `protect_secret_dpapi`, `unprotect_secret_dpapi`, `AppConfig::ai_config`, the 6 `ai_*` fields on `AppConfig`, DPAPI calls in `load_config`/`save_config`, and DPAPI/AI unit tests; remove unused `base64`/`LocalFree`/`Crypt*` imports.
- `native/src/providers/metadata.rs`: remove `chapters`, `local_tracklist`, `preferred_language`, `preferred_iso_lang`, `preferred_providers`, `search_keywords`, `thumbnail_url`, `video_frame_jpeg`, `caption_excerpt` from `TrackContext`; remove `search_keywords`, `ai_reason`, `ai_ocr_text`, `ai_directed`, `is_non_music` from `ResolvedTrack`.
- `native/src/providers/resolver.rs`: remove Stage C AI/Vision/Tracklist/models code (`AiImagePart` through `list_ai_models`, AI JSON response structs, image fetch/sanitization, URL/DNS SSRF checks for AI endpoints, and AI unit tests). Retain Stage A (`resolve_local`), Stage B (`resolve_local_and_catalog` + iTunes/Deezer + 30-day `resolve_cache`), and `read_response_text_bounded`. Remove `read_response_bytes_bounded` if unused.
- `native/src/lyrics.rs`: remove `ai_reason`, `ai_ocr_text`, `resolved_keywords`, `is_non_music` from `MatchedLyrics` & `MatchOutcome`; remove `ai_tried` from `DiskCacheEntry`; remove `ai_http_client`, `should_run_proactive_ai`, `should_abort_online_search_for_youtube_cc`, `extract_compilation_tracklist_with_ai`, `list_ai_models`, `ai_directed` Wave-1 / `search_keywords` branches in `run_provider_race`, and `force_ai`/`ai_cfg`/`debounce_ms` parameters from `match_track_with_context`. Delete AI-only tests in `lyrics.rs`.
- `native/src/bridge_http.rs`: delete `LocalTracklistEntry`, `AiTracklistChapter`, `AiTracklistRequest`, `AiTracklistItem`, `AiTracklistResponse`, `AiModelsRequest`, `AiModelsResponse`, `MAX_CONCURRENT_AI_JOBS`, `MAX_AI_TRACKLIST_BODY_BYTES`, `AI_REQUEST_DEADLINE`, `RequestValidation::AiTracklist`, `RequestValidation::AiModels`, and the `/ai-tracklist` & `/ai-models` match arms (so `validate_http_headers` returns `404`). Remove `fetcher` and `ai_config` from `BridgeDeps`; remove `chapters`, `local_tracklist`, `preferred_language`, `preferred_providers`, `search_keywords`, `thumbnail_url`, `video_frame_jpeg` from `ExtensionMediaPacket`; remove `resolved_keywords` and `ai_*` fields from `AppRemoteState` and `RemoteControlPatch`; drop `allowVideoFrame` from `build_update_response_json`. Update/prune AI-specific tests in `bridge_http.rs` while keeping all Host/Origin/DNS-rebinding/Transfer-Encoding/diagnostics security tests intact.
- `native/src/main.rs` & `native/src/state/{mod,events,remote}.rs`: remove `shared_ai_config`, `apply_ai_config_patch`, `extract_caption_excerpt`, `resolved_keywords`, `ai_reason`, `ai_ocr_text`, `trigger_ai_identify`, `force_ai` parameter, `is_non_music` branch in `not_found_status_hint`, and `got_new_frame`/`got_new_thumb` in `classify_ext_meta_upgrade`.

- [ ] **Step 4: Run full Rust test suite and Clippy**

Run: `cargo test --manifest-path native/Cargo.toml; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: All tests PASS (including the 3 new backward-compat/404 tests), Clippy exits 0 with zero warnings.

- [ ] **Step 5: Commit**

Run:
```powershell
git add native/Cargo.toml native/src/config.rs native/src/providers/metadata.rs native/src/providers/resolver.rs native/src/lyrics.rs native/src/bridge_http.rs native/src/main.rs native/src/state/mod.rs native/src/state/events.rs native/src/state/remote.rs
git commit -m "refactor(core): remove AI song ID, vision OCR, AI tracklist, and DPAPI"
```

---

### Task 3: Remove Rust `tts:` Branches & Slim Win32 Tray Menu

**Files:**
- Modify: `native/src/menu.rs`
- Modify: `native/src/state/menu_actions.rs`
- Modify: `native/src/state/mod.rs`
- Modify: `native/src/state/events.rs`
- Modify: `native/src/state/remote.rs`

**Interfaces:**
- Consumes: `AppState::clear_time_anchors`, `AppState::tap_sync_hotkey`, `AppState::snap_to_corner`, `AppState::open_release_page`, `AppState::trigger_update_check`, `SmtcController`
- Produces:
  - `state::should_smtc_preempt_extension(ext_is_fresh: bool, ext_is_playing: bool, ext_track_sig: &str, snap_is_playing: bool, snap_is_stopped: bool, snap_track_sig: &str) -> bool`
  - `state::decide_cc_policy(cc_user_enabled: bool, cc_is_asr: bool, is_music: bool) -> CcPolicyDecision`
  - Slim `menu::MenuSnapshot` with `pub locked: bool`, `pub display_mode: DisplayMode`, `pub show_translation: bool`, `pub corner: String`, `pub smtc_pinned_app: Option<String>`, `pub smtc_blocked_count: usize`, `pub visible: bool`, `pub showcase_active: bool`, `pub track_title: String`, `pub source_badge: String`, `pub current_offset_ms: i32`, `pub lyric_rate: f64`, `pub anchors_count: usize`, `pub has_manual_override: bool`, `pub current_smtc_app_id: String`, `pub menu_smtc_apps: Vec<String>`, `pub update_latest_version: Option<String>`
  - `menu::should_show_clear_anchors(anchors_count: usize, lyric_rate: f64) -> bool`

- [ ] **Step 1: Write unit tests for simplified TTS-free policies and conditional Tray Menu Tap-Sync undo (Review Focus #4)**

In `native/src/state/mod.rs` (`mod tests`) and `native/src/menu.rs` (`#[cfg(test)] mod tests`):
```rust
#[test]
fn test_should_show_clear_anchors_conditional_visibility() {
    assert!(!should_show_clear_anchors(0, 1.0));
    assert!(!should_show_clear_anchors(0, 1.005));
    assert!(should_show_clear_anchors(1, 1.0));
    assert!(should_show_clear_anchors(0, 1.20));
    assert!(should_show_clear_anchors(0, 0.85));
}
```
And in `native/src/state/mod.rs` (`mod tests`):
- Update `should_smtc_preempt_extension` tests to the 6-argument signature (confirming paused YouTube yields only when `snap_track_sig != ext_track_sig`).
- Update `decide_cc_policy` tests to the 3-argument signature (music + background ASR -> `Ignore`, music + user/manual CC -> `BufferAsFallback`, non-music spoken -> `ApplyImmediately`).

- [ ] **Step 2: Run targeted tests to verify they fail**

Run: `cargo test --manifest-path native/Cargo.toml test_should_show_clear_anchors`
Expected: FAIL (`should_show_clear_anchors` not defined).

- [ ] **Step 3: Strip `tts:` branches and slim `menu.rs` + `state/menu_actions.rs`**

- Remove all `tts:` / `is_tts` / `ext_is_tts` checks in `state/mod.rs`, `state/events.rs`, `state/remote.rs`, and `DspRunInput`. Remove `Some("tts")` arm in `apply_youtube_captions`.
- In `native/src/menu.rs`:
  - Keep ONLY the ~25 `CMD_*` constants listed in Spec Section 6.4: `CMD_TOGGLE_LOCK`, `CMD_TOGGLE_VISIBLE`, `CMD_TOGGLE_PLAY`, `CMD_TOGGLE_SHOWCASE`, `CMD_MODE_KINETIC`, `CMD_MODE_SCROLL`, `CMD_MODE_KARAOKE`, `CMD_TOGGLE_TRANSLATION`, `CMD_CORNER_BR/BL/TR/TL`, `CMD_OFFSET_M1000/M100/ZERO/P100/P1000`, `CMD_REMIX_TAP_SYNC`, `CMD_REMIX_CLEAR_ANCHORS`, `CMD_REFETCH_LYRICS`, `CMD_CLEAR_OVERRIDE`, `CMD_OPEN_DATA_DIR`, `CMD_CHECK_UPDATE`, `CMD_OPEN_RELEASE`, `CMD_QUIT`, `CMD_SMTC_AUTO`, `CMD_SMTC_BLOCK_CURRENT`, `CMD_SMTC_CLEAR_BLOCKED`, `CMD_SMTC_PIN_BASE`, `CMD_SMTC_PIN_MAX`.
  - Delete all removed `CMD_*` constants and their submenus (Theme, Font Scale, Float Speed, Backdrop, FX toggle, ±5s/±0.25s, Remix rates, Auto-sync CC/Audio, Resync CC, Save Remix `.lrc`, 5 Provider toggles, 9 Overlay Behavior toggles, Clear cache).
  - Add `pub fn should_show_clear_anchors(anchors_count: usize, lyric_rate: f64) -> bool { anchors_count > 0 || (lyric_rate - 1.0).abs() >= 0.01 }` and gate `CMD_REMIX_CLEAR_ANCHORS` on it inside Submenu 3 (`Đồng bộ nhanh`).
  - Slim `MenuSnapshot` so it copies only the needed fields (no full `AppConfig` clone).
- In `native/src/state/menu_actions.rs` & `native/src/state/mod.rs` & `native/src/state/remote.rs`: remove dead menu command arms, update `build_menu_snapshot`, and remove unused imports (e.g. `CMD_THEME_*`, `CMD_SCALE_*`, `CMD_PROV_*`, etc.) while keeping every setting working via `apply_remote_control` (`POST /control`).

- [ ] **Step 4: Run full Rust test suite and Clippy**

Run: `cargo test --manifest-path native/Cargo.toml; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: All tests PASS, Clippy exits 0 with zero warnings.

- [ ] **Step 5: Commit**

Run:
```powershell
git add native/src/menu.rs native/src/state/menu_actions.rs native/src/state/mod.rs native/src/state/events.rs native/src/state/remote.rs
git commit -m "refactor(state,menu): remove Rust tts branches and slim Win32 tray menu"
```

---

### Task 4: Decompose `AppState` into 5 Bounded Sub-Structs & Split `process_incoming_events`

**Files:**
- Create: `native/src/state/types.rs`
- Modify: `native/src/state/mod.rs`
- Modify: `native/src/state/events.rs`
- Modify: `native/src/state/menu_actions.rs`
- Modify: `native/src/state/remote.rs`
- Modify: `native/src/main.rs`

**Interfaces:**
- Consumes: All existing domain types (`TrackContext`, `LyricWordBubble`, `SyncedLine`, `MatchedLyrics`, `LyricTimeMap`, `VersionKind`, `AudioCaptureState`, `DspLockKind`, `CachedLineWords`, `SmtcSnapshot`, `UpdateStatus`, `ReleaseInfo`, `ReferenceCc`, `AlignmentResult`)
- Produces (in `native/src/state/types.rs`, re-exported/used by `state` & `main.rs`):
  - `pub struct TrackSessionState` with `pub fn new(initial_hint: String) -> Self`, `pub fn cancel_active_lookup(&mut self)`, `pub fn reset_lyric_state(&mut self, clear_ref_cc: bool)`
  - `pub struct DspSessionState` with `pub fn new(now: Instant) -> Self`, `pub fn reset_session(&mut self)`, `pub fn reset_word_cache_state(&mut self)`
  - `pub struct SourceArbitrationState` with `pub fn new() -> Self`
  - `pub struct OverlayUiState` with `pub fn new(now: Instant, autostart_enabled: bool) -> Self`
  - `pub struct UpdateCheckState` with `pub fn new(startup_abort: Option<tokio::task::AbortHandle>) -> Self`
  - `AppState` fields: core runtime handles/channels + `pub track: TrackSessionState`, `pub dsp: DspSessionState`, `pub source: SourceArbitrationState`, `pub ui: OverlayUiState`, `pub updater: UpdateCheckState`
  - `native/src/state/events.rs`: `process_incoming_events(&mut self) -> Vec<WindowAction>` delegating in exact order to `drain_notices`, `drain_dsp_events`, `drain_update_events`, `drain_diagnostics_requests`, `drain_control_requests`, `drain_lyrics_ready`, `drain_extension_packets` (with `handle_ext_ad_state`, `handle_ext_track_or_meta_change`, `handle_ext_captions`), and `drain_smtc_events`.

- [ ] **Step 1: Write unit tests for `TrackSessionState` & `DspSessionState` reset invariants**

In `native/src/state/mod.rs` (`mod tests`), add a test verifying:
```rust
#[test]
fn test_track_and_dsp_substruct_resets_leave_no_stale_state() {
    let mut track = TrackSessionState::new(String::new());
    track.has_online_lyrics = true;
    track.user_picked_candidate = true;
    track.plain_upgraded_by_cc = true;
    track.sync_status_badge = "🎧 DSP: Lock".to_string();
    track.ref_cc = Some(ReferenceCc {
        video_id: "vid1".to_string(),
        cues: Vec::new(),
        lang: Some("en".to_string()),
        is_asr: false,
    });
    track.reset_lyric_state(false);
    assert!(!track.has_online_lyrics);
    assert!(!track.user_picked_candidate);
    assert!(!track.plain_upgraded_by_cc);
    assert!(track.ref_cc.is_some());
    track.reset_lyric_state(true);
    assert!(track.ref_cc.is_none());

    let mut dsp = DspSessionState::new(Instant::now());
    dsp.track_gen = 3;
    dsp.active_session_key = "k".to_string();
    dsp.pause_hold_sec = Some(12.0);
    dsp.plain_pos = Some(5.0);
    dsp.visual_offset_bias_sec = -0.3;
    dsp.worker_audible_sec = 4.5;
    dsp.reset_session();
    assert_eq!(dsp.track_gen, 4);
    assert!(dsp.active_session_key.is_empty());
    assert!(dsp.pause_hold_sec.is_none());
    assert!(dsp.plain_pos.is_none());
    assert_eq!(dsp.visual_offset_bias_sec, 0.0);
    assert!((dsp.session_audible_sec - 4.5).abs() < 1e-6);
    assert_eq!(dsp.worker_audible_sec, 0.0);

    dsp.word_cache_key = "wc".to_string();
    dsp.word_cache_complete = true;
    dsp.applied_word_timings = true;
    dsp.reset_word_cache_state();
    assert!(dsp.word_cache_key.is_empty());
    assert!(!dsp.word_cache_complete);
    assert!(!dsp.applied_word_timings);
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --manifest-path native/Cargo.toml test_track_and_dsp_substruct_resets`
Expected: FAIL (`TrackSessionState` and `DspSessionState` not defined).

- [ ] **Step 3: Create `native/src/state/types.rs` and migrate `AppState` + `main.rs` + `state/*.rs`**

- Create `native/src/state/types.rs` defining `TrackSessionState`, `DspSessionState`, `SourceArbitrationState`, `OverlayUiState`, and `UpdateCheckState` per Spec Section 6.5, implementing their `new(...)` constructors and explicit reset methods (`cancel_active_lookup`, `reset_lyric_state`, `reset_session`, `reset_word_cache_state`).
- Declare `pub mod types;` (or `mod types; pub use types::*;`) in `native/src/state/mod.rs` and replace the flat fields on `AppState` with `track`, `dsp`, `source`, `ui`, `updater`.
- Update `native/src/main.rs` to construct `AppState` using those 5 constructors (cutting ~100 lines of boilerplate field initialization from `main()`).
- Update field accesses across `state/mod.rs`, `state/events.rs`, `state/menu_actions.rs`, and `state/remote.rs`, ensuring all track reset paths delegate to `self.track.reset_lyric_state(...)`, `self.dsp.reset_session()`, and `self.dsp.reset_word_cache_state()`.
- Refactor `native/src/state/events.rs`: split `process_incoming_events` into the concise dispatcher calling the 8 private drain methods (`drain_notices`, `drain_dsp_events`, `drain_update_events`, `drain_diagnostics_requests`, `drain_control_requests`, `drain_lyrics_ready`, `drain_extension_packets`, `drain_smtc_events`) in exact priority order, and extract `handle_ext_ad_state`, `handle_ext_track_or_meta_change`, and `handle_ext_captions` inside `drain_extension_packets` so no single function in `events.rs` exceeds ~180 lines.

- [ ] **Step 4: Run full Rust test suite, Clippy, and verify function length bound in `events.rs`**

Run: `cargo test --manifest-path native/Cargo.toml; cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings`
Expected: All tests PASS, Clippy exits 0 with zero warnings, and `process_incoming_events` + every helper in `state/events.rs` is concise and well under 180 lines.

- [ ] **Step 5: Commit**

Run:
```powershell
git add native/src/state/types.rs native/src/state/mod.rs native/src/state/events.rs native/src/state/menu_actions.rs native/src/state/remote.rs native/src/main.rs
git commit -m "refactor(state): decompose AppState into 5 sub-structs and split event loop"
```

---

### Task 5: Strip TTS Reader, AI/Vision/Tracklist & 1-Click Updater from Chrome Extension

**Files:**
- Delete: `youtube-extension/reader_inject.js`
- Modify: `youtube-extension/manifest.json`
- Modify: `youtube-extension/background.js`
- Modify: `youtube-extension/injected.js`
- Modify: `youtube-extension/content.js`
- Modify: `youtube-extension/popup.html`
- Modify: `youtube-extension/popup.js`
- Modify: `youtube-extension/popup.css`

**Interfaces:**
- Consumes: Native HTTP Bridge endpoints (`GET /health`, `GET /state`, `GET /diagnostics`, `POST /update`, `POST /control` with `"open_release"` action and no `ai_*` / `allowVideoFrame` / `install_update`)
- Produces:
  - 3-tab Extension Popup (`pageMusic`, `pageStyle`, `pageSettings`) with valid ARIA tabs and zero dead `getElementById` references
  - Minimal `manifest.json` (`permissions: ["storage", "activeTab", "scripting"]`, no `tts`, no `contextMenus`, no `optional_host_permissions`, no `commands`)
  - Clean `content.js` / `injected.js` retaining YouTube CC capture, Content ID, description/keywords/category, and local mix/album tracklist parsing (`SELECT_TRACKLIST_ITEM`, `GET_TRACKLIST_STATE`) without `<video>` JPEG frame capture or `/ai-tracklist` calls

- [ ] **Step 1: Delete `reader_inject.js` and update `manifest.json` + `background.js`**

- Remove `youtube-extension/reader_inject.js`.
- Update `youtube-extension/manifest.json`:
  - `name`: `"Float Lyric — Điều khiển App & YouTube CC"`
  - `description`: `"Gửi phụ đề YouTube CC và điều khiển trực tiếp thông số Float Lyric Windows (bù trễ, màu sắc, kiểu hiển thị, nguồn lời...)."`
  - `action.default_title`: `"Float Lyric — Điều khiển & YouTube CC"`
  - `permissions`: `["storage", "activeTab", "scripting"]`
  - Delete `optional_host_permissions` and `commands`.
- Update `youtube-extension/background.js`: delete all TTS state, `chrome.tts`, `TTS_SESSION_KEY`, `SETTINGS_KEY`, `registerContextMenus`, `chrome.contextMenus`, `chrome.commands`, `startReadingTab`, auto-next chapter logic, and TTS message handlers. Keep YouTube `/update` relay, `SESSION_KEY` active-tab arbitration, `bootReattach` (`chrome.scripting.executeScript` for `injected.js` + `content.js` on YouTube/YouTube Music tabs), tab close stop reporting, and bridge relay helpers.

- [ ] **Step 2: Clean `injected.js` and `content.js`**

- `youtube-extension/injected.js`: remove `thumbnailUrl` extraction from `VIDEO_META` (keep `chapters`, `musicAttribution`, `musicAttributions`, `description`, `keywords`, `category`, and all timedtext `json3`/`srv3`/`xml` capture).
- `youtube-extension/content.js`: remove `<video>` JPEG frame capture (`frameCanvas`, `lumaCanvas`, `sentFrameForKey`, `bridgeAllowsVideoFrame`, `frameRetryForKey`, `frameRetryTimer`, canvas helpers, `CAPTURE_VIDEO_FRAME`), remove `thumbnailUrl` forwarding, remove `/ai-tracklist` / `aiExtracted` / `EXTRACT_AI_TRACKLIST` logic and AI-only fields (`chapters`, `localTracklist`, `preferredLanguage`, `preferredProviders`, `searchKeywords`, `thumbnailUrl`, `videoFrameJpeg`) from the `/update` payload. Keep local description/chapters/Content-ID tracklist parsing and `SELECT_TRACKLIST_ITEM` / `GET_TRACKLIST_STATE` handlers intact.

- [ ] **Step 3: Clean `popup.html`, `popup.js`, and `popup.css`**

- `youtube-extension/popup.html`:
  - Remove `#tabReader` and `<section id="pageReader">`; keep 3 tabs (`#tabMusic`, `#tabStyle`, `#tabSettings`).
  - In `#updateBanner`: remove `#btnInstallUpdate` and `#btnReloadExt`; keep a single primary `#btnOpenRelease` button (`"Mở trang tải (GitHub)"`).
  - In `#pageMusic`: remove `#appAiPlanBox`, AI identify button, and AI tracklist button (keep track header, candidate switcher, manual query override, offset/Remix/Tap-Sync controls, and local tracklist selector).
  - In `#pageSettings`: remove the AI accordion (`AI nhận diện bài & chọn nguồn`), update update-check subtext to remove SHA-256 1-click claim, remove unused SVG `<symbol>` definitions (`#ic-book`, `#ic-bot`, `#ic-prev`, `#ic-next`, `#ic-stop`, `#ic-fast-fwd` if unreferenced).
- `youtube-extension/popup.js`:
  - Remove all Reader tab bindings/state/`chrome.tts` voice loading, all AI config/preset/model-list/identify/AI-tracklist bindings, `btnInstallUpdate`/`btnReloadExt` listeners, and `pageReader` offline-bypass logic.
  - Wire `#btnOpenRelease` to open validated `https://github.com/AcAndie/Float_Lyric/releases/...` via `chrome.tabs.create`.
  - Update 3-tab switching & keyboard ArrowLeft/ArrowRight navigation.
- `youtube-extension/popup.css`: prune unused Reader/AI-only CSS rules while keeping all remaining styles intact.

- [ ] **Step 4: Run JS syntax checks + DOM/ID/permission/residual-reference verification (Review Focus #5)**

Run:
```powershell
foreach ($f in @('background.js','content.js','injected.js','popup.js')) {
    node --check "youtube-extension/$f"
    if ($LASTEXITCODE -ne 0) { throw "node --check failed on $f" }
}
@'
const fs = require('fs');
const manifest = JSON.parse(fs.readFileSync('youtube-extension/manifest.json', 'utf8'));
if (JSON.stringify(manifest.permissions) !== JSON.stringify(['storage','activeTab','scripting'])) throw new Error('Bad permissions: ' + JSON.stringify(manifest.permissions));
if (manifest.optional_host_permissions) throw new Error('optional_host_permissions still present');
if (manifest.commands) throw new Error('commands still present');
if (fs.existsSync('youtube-extension/reader_inject.js')) throw new Error('reader_inject.js still exists');
const html = fs.readFileSync('youtube-extension/popup.html', 'utf8');
const js = fs.readFileSync('youtube-extension/popup.js', 'utf8');
const htmlIds = new Set([...html.matchAll(/\bid="([^"]+)"/g)].map(m => m[1]));
const missing = [...js.matchAll(/getElementById\(['"]([^'"]+)['"]\)/g)].map(m => m[1]).filter(id => !htmlIds.has(id));
if (missing.length) throw new Error('Missing HTML IDs referenced by popup.js: ' + [...new Set(missing)].join(', '));
const forbidden = /(reader_inject|chrome\.tts|ai-tracklist|ai-models|videoFrameJpeg|install_update|btnReloadExt|pageReader|tabReader)/;
for (const name of ['manifest.json','background.js','content.js','injected.js','popup.html','popup.js']) {
  const txt = fs.readFileSync('youtube-extension/' + name, 'utf8');
  const m = txt.match(forbidden);
  if (m) throw new Error('Residual forbidden token ' + m[0] + ' in ' + name);
}
console.log('Extension verification PASSED');
'@ | node
if ($LASTEXITCODE -ne 0) { throw "Extension verification failed" }
```
Expected: `node --check` passes on all 4 JS files and prints `Extension verification PASSED`.

- [ ] **Step 5: Commit**

Run:
```powershell
git add -A youtube-extension/
git commit -m "refactor(ext): remove TTS reader, AI/Vision UI, and 1-click updater from extension"
```

---

### Task 6: Update Packaging Copy, README & Final Release Verification

**Files:**
- Modify: `scripts/package-release.ps1`
- Modify: `README.md`

**Interfaces:**
- Consumes: Final compiled `native/target/release/float-lyric.exe` and cleaned `youtube-extension/`
- Produces: Accurate `README.md` and `scripts/package-release.ps1` release instructions reflecting the trimmed Project 1 scope (keeping `SHA256SUMS.txt` generation in `package-release.ps1` for manual verification)

- [ ] **Step 1: Update `scripts/package-release.ps1` and `README.md`**

- In `scripts/package-release.ps1`: update the embedded quick-start guide text so it describes opening GitHub Releases to download updates instead of 1-click self-update / auto-relaunch, while retaining ZIP packaging and `SHA256SUMS.txt` generation.
- In `README.md`:
  - Update Extension section from 4 tabs (`Nhạc · Giao diện · Đọc trang · Cài đặt`) to 3 tabs (`Nhạc · Giao diện · Cài đặt`), removing Read Mode / TTS (`Alt+Shift+R`), AI Song ID / Vision OCR / DPAPI section, and 1-click self-update ZIP/rollback claims.
  - Update Update section to describe lightweight GitHub Releases version check (opt-out) + direct GitHub Release link.
  - Update Tray Menu & Hotkeys table (remove `Alt+Shift+R`, keep the 5 global Windows hotkeys).
  - Update unit test count note if mentioned explicitly.

- [ ] **Step 2: Run full end-to-end verification suite**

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
Get-Item native\target\release\float-lyric.exe | Select-Object Name, Length
```
Expected: All Rust unit tests pass, Clippy passes with 0 warnings, Release `.exe` compiles cleanly, all 4 extension JS files pass `node --check`.

- [ ] **Step 3: Commit**

Run:
```powershell
git add scripts/package-release.ps1 README.md
git commit -m "docs: update README and release script copy for Project 1 scope trim"
```
