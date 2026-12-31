# Project 1: Scope Trim (Level 2) & Core State Decomposition — Design Specification

**Date:** 2026-12-31  
**Status:** Approved  
**Project:** Float Lyric (`native/` + `youtube-extension/`)

---

## 1. Roadmap Context

This specification is **Project 1 of 3** in the agreed Float Lyric simplification and core-quality roadmap:

1. **Project 1 (this spec) — Scope Trim (Level 2) & Core State Decomposition:** Remove non-core subsystems (TTS Web Reader, AI Song ID / Vision OCR / AI Tracklist, hand-rolled ZIP/SHA-256 self-updater), slim the duplicated Win32 Tray Menu, decompose the 129-field `AppState` God Struct into bounded sub-structs, and split the 1,021-line event loop.
2. **Project 2 (future spec) — Tier 1 Pure-DSP Prosody Engine (0 MB):** Enable WASAPI loopback for both speeches/YouTube CC and music, extracting live loudness, pitch contour, micro-pauses, and speaking cadence to drive expressive rhythm and emphasis in Kinetic/Karaoke/Scroll.
3. **Project 3 (future spec) — Tier 2 Optional Local Constrained Phonetic Aligner (~35–65 MB offline):** Add an opt-in lightweight local multilingual acoustic encoder + constrained Viterbi/DP aligner to lock word-level timing against existing YouTube CC and scraped lyrics across diverse video variants.

Project 1 must ship independently as a compiling, tested, clean baseline with zero regressions to core floating lyrics / YouTube CC / overlay functionality.

---

## 2. Intent & Why

Float Lyric's true core purpose is narrow and clear:
1. Acquire accurate song lyrics (from existing online lyric databases) or accurate speech/dialogue captions (from YouTube CC).
2. Render them smoothly in a compact, karaoke-accurate Windows corner overlay (Kinetic rising words, Soft Scroll, Karaoke) for reading or desktop ambience.

Today, the codebase has grown to ~41,682 production lines (~33,117 Rust + ~8,565 vanilla JS/HTML/CSS with zero extension tests) because it accumulated multiple heavy, non-core subsystems and structural debt:
- A complete **Web Novel/Article TTS Reader** embedded inside the lyrics extension (`reader_inject.js`, `chrome.tts` controller, Reader tab, Rust `tts:` special cases).
- A **Multimodal AI Song Identifier, Vision OCR, and AI Tracklist Extractor** (7 presets, Windows DPAPI key encryption, `<video>` JPEG frame capture, `/ai-tracklist`, `/ai-models`, ~1,400+ LOC of LLM/vision/SSRF plumbing) that is disabled by default.
- A **1,066-LOC hand-rolled ZIP/SHA-256/CRC-32 self-updater** with in-place extension rollback and `--relaunch` choreography, even though Chrome still requires manual reload of unpacked extensions.
- A **129-field flat `AppState` God Struct**, a **1,021-line monolithic `process_incoming_events`**, and a **72-command Win32 Tray Menu** duplicating nearly every setting already in the Extension Popup.

Removing these non-core subsystems and establishing clean state boundaries cuts ~6,000–7,500 lines of high-maintenance code and creates a clean architectural seam (`DspSessionState` + decomposed event handlers) for Projects 2 and 3.

---

## 3. Goals, Non-Goals & Anti-Goals

### Goals
1. **Remove TTS Web Reader completely:** Delete `youtube-extension/reader_inject.js`, remove the `Đọc trang` tab and all `chrome.tts` / context-menu / command logic from the extension, strip unnecessary manifest permissions (`tts`, `contextMenus`, `optional_host_permissions`, `toggle-read-page`), and remove all `tts:` special-case branches in Rust.
2. **Remove AI Song ID, Vision OCR, AI Tracklist & DPAPI completely:** Strip Stage C AI/Vision/Tracklist logic from `providers/resolver.rs`, `lyrics.rs`, `providers/metadata.rs`, `config.rs`, `bridge_http.rs`, `state/`, `main.rs`, and `youtube-extension/` (`content.js`, `injected.js`, `popup.html`, `popup.js`), and remove unused `Win32_Security` / `Win32_Security_Cryptography` features from `native/Cargo.toml`.
3. **Slim `updater.rs` to check-and-open-release:** Keep lightweight GitHub Releases version checking (`auto_check_updates` + manual check) and open the validated release URL in the browser; delete hand-rolled SHA-256, CRC-32, ZIP extraction, `.exe` swap/rollback, extension rollback, `--relaunch`, and `--extension-updated`.
4. **Slim Win32 Tray Menu to focused quick controls + desktop-only SMTC filtering:** Reduce `menu.rs` and `state/menu_actions.rs` from 72 `CMD_*` constants to ~25 focused commands; keep detailed appearance, provider, and system toggles in the 3-tab Extension Popup (`Nhạc`, `Giao diện`, `Cài đặt`).
5. **Decompose `AppState` & split `process_incoming_events`:** Group `AppState`'s flat fields into cohesive owned sub-structs with explicit `reset()` boundaries (notably isolating all Audio DSP fields into `DspSessionState`), and break `process_incoming_events` into per-source drain methods preserving exact event priority.
6. **Preserve backward compatibility with existing user data:** Legacy `%APPDATA%\FloatLyric\native_config.json` and disk caches (`lrc_cache/`, `resolve_cache/`, `dsp_word_cache/`) containing removed fields (`ai_*`, `ai_tried`, etc.) must deserialize cleanly without errors or settings loss.
7. **Keep core lyrics, sync, and overlay features intact:** All 5 lyric providers (AMLL, LRCLIB, NetEase, Kugou, QQ), Stage A+B local & iTunes/Deezer metadata resolution, local YouTube description/chapters mix tracklist parsing, manual `.lrc` drag-and-drop & query override, YouTube CC capture & auto-sync (`align.rs`), existing Audio DSP sync (`audio_capture.rs` / `dsp_sync.rs`), Tap-to-Sync (`Ctrl+Alt+T`), and all 3 rendering modes continue working identically.

### Non-Goals
- **No rendering or visual redesign** of Kinetic Burst, Soft Scroll, or Karaoke modes (Project 2).
- **No changes to Audio DSP algorithms or enabling WASAPI on YouTube CC speeches** (Project 2) — DSP is kept temporarily as-is, only its `AppState` fields are encapsulated into `DspSessionState`.
- **No local phonetic/CTC/Whisper model integration** (Project 3).
- **No JS build toolchain or framework migration** for `youtube-extension/` (must remain zero-build vanilla JS/HTML/CSS compatible with `Load unpacked`).
- **No rewrite of `bridge_http.rs` onto `hyper`/`axum`** (keep the lightweight zero-dependency Tokio TCP server; remove dead AI routes/fields only).
- **No removal of `base64` or `miniz_oxide` crates** from `native/Cargo.toml` — both are still required by `providers/kugou.rs`, `providers/qqmusic.rs`, and `lrc.rs`.

### Anti-Goals (Unacceptable Failure Modes)
- **Corrupting or resetting existing user configs/overrides:** Loading a v0.5.0 `native_config.json` (with `ai_provider`, `ai_api_key: "dpapi:..."`, etc.) must NOT fail deserialization or wipe position, theme, offsets, `track_time_maps`, or `track_query_overrides`.
- **Regressing desktop-only (no-extension) usage:** Users running `float-lyric.exe` alone (e.g., with Spotify/VLC via SMTC) must still be able to lock/unlock, show/hide, play/pause, showcase, switch display mode, toggle translations, snap corner, adjust quick sync offset / Tap-Sync, refetch/clear manual `.lrc`, pin/block SMTC sources, open data folder, check updates, and quit via Tray Menu.
- **Weakening HTTP bridge security:** Retaining strict `Host`, `Origin`, `Content-Type`, duplicate-header, and `Transfer-Encoding` checks on the remaining endpoints (`/health`, `/state`, `/update`, `/control`, `/diagnostics`) is mandatory.
- **Leaving orphaned permissions or dead UI affordances:** No leftover `tts`/`contextMenus`/`optional_host_permissions` in `manifest.json`, no dead AI/Reader/1-click-update controls in `popup.html`/`popup.js`, and no dead `#[allow(dead_code)]` silencers hiding removed paths.

---

## 4. Hard Constraints

- **Platform & Toolchain:** Windows 10/11 (`stable-x86_64-pc-windows-msvc`), Rust edition 2021.
- **Dependencies (`native/Cargo.toml`):**
  - Zero new crates added.
  - Keep `base64` and `miniz_oxide` (used by Kugou KRC decompression, KRC `[language:]`, and QQ Music base64).
  - Remove `Win32_Security` and `Win32_Security_Cryptography` from `windows` features (no longer needed once DPAPI is removed).
- **Extension (`youtube-extension/manifest.json`):**
  - Manifest V3, `minimum_chrome_version: "111"`.
  - `permissions`: `["storage", "activeTab", "scripting"]` (drop `"tts"` and `"contextMenus"`).
  - `host_permissions`: `["http://127.0.0.1:18973/*", "https://www.youtube.com/*", "https://music.youtube.com/*"]`.
  - Remove `optional_host_permissions` and `commands` (`toggle-read-page`).
- **Verification Gates:**
  - `cargo test --manifest-path native/Cargo.toml` passes completely.
  - `cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings` passes with 0 warnings.
  - `cargo build --release --manifest-path native/Cargo.toml` succeeds.
  - `node --check` passes on every remaining `.js` file in `youtube-extension/` (`background.js`, `content.js`, `injected.js`, `popup.js`).

---

## 5. Approaches Considered & Selected

This specification implements the **Scope Trim (Level 2) + State Decomposition** foundation of the user-selected **Hybrid 2-Tier (Approach 2)** roadmap:

| Option Considered | Summary | Trade-offs | Decision |
|---|---|---|---|
| **Level 1 (Refactor-only)** | Keep all features (TTS, AI/Vision, Self-Updater) and only split `AppState` / `events.rs`. | Zero feature cuts, but preserves ~6,000+ LOC of non-core maintenance burden unrelated to lyrics/captions. | Rejected by user |
| **Level 2 + Approach 2 (Selected, 3 sequential projects)** | Cut non-core subsystems & decompose state first (**Project 1**), then build Pure-DSP Prosody (**Project 2**), then add Optional Local Constrained Phonetic Aligner (**Project 3**). | Immediately eliminates non-core bloat and creates clean `AppState`/`DspSessionState` boundaries before investing in Projects 2 & 3; each project ships working, verified software. | **Selected by user** |
| **Level 2 + Approach 1 / Approach 3** | Pure-DSP-only broad phonetic matching or minimal sync without Tier 2 phonetic aligner. | Smaller long-term footprint, but either hits hard DSP noise ceiling on dense music (Approach 1) or leaves diverse video sync manual (Approach 3). | Rejected by user |

---

## 6. Detailed Specification by Subsystem

### 6.1 Remove TTS Web Reader

#### Extension (`youtube-extension/`)
- **Delete file:** `youtube-extension/reader_inject.js`.
- **`manifest.json`:**
  - Update `name` to `"Float Lyric — Điều khiển App & YouTube CC"`, `description` to remove TTS/reader mention, and `action.default_title` to `"Float Lyric — Điều khiển & YouTube CC"`.
  - Set `permissions` to `["storage", "activeTab", "scripting"]`.
  - Delete `optional_host_permissions` and `commands`.
- **`background.js`:**
  - Remove all TTS state (`tts`, `chapterSeq`, `readSessionToken`, `ttsHeartbeatTimer`, `pendingAutoRead`, `TTS_SESSION_KEY`, `SETTINGS_KEY`), `loadTtsSettings`/`saveTtsSettings`, `persistTtsSession`/`restoreTtsSession`, `capSessionSentences`, all `chrome.tts.*` calls, `registerContextMenus`, `chrome.contextMenus.onClicked`, `chrome.commands.onCommand`, `startReadingTab`, `stopReading`, auto-next chapter handlers, and TTS message switch arms.
  - **Keep intact:** `BRIDGE_BASE` / `BRIDGE_ENDPOINT` relay, backoff handling, `SESSION_KEY` active-tab arbitration (`activePlayingTabId`, `activePlayingAt`), `bootReattach` hot-reattach on already-open YouTube / YouTube Music tabs via `chrome.scripting.executeScript` (`injected.js` + `content.js`), tab close/navigation stop reporting, and popup-to-bridge fetch forwarding.
- **`popup.html`, `popup.js`, `popup.css`:**
  - Remove `tabReader` button and `<section id="pageReader">` completely; navigation becomes 3 tabs (`Nhạc`, `Giao diện`, `Cài đặt`) with valid ARIA `role="tablist"` / `aria-controls` / keyboard Arrow navigation.
  - Remove all reader element references, listeners, `chrome.tts` voice queries, and reader-only CSS/SVG symbols (`#ic-book`, `#ic-prev`, `#ic-next`, `#ic-stop`, `#ic-fast-fwd` if not used elsewhere).
  - Remove `appOfflineView` special-case bypass that previously kept the Reader tab visible when the desktop app was offline (all 3 remaining tabs control/reflect the desktop app, so offline state displays `appOfflineView` cleanly across tabs).

#### Native Rust (`native/src/`)
- Remove every `tts:` / `is_tts` / `ext_is_tts` check and branch across:
  - `state/mod.rs`: simplify `should_smtc_preempt_extension` (drop `ext_is_tts` parameter — a paused YouTube tab yields to actively playing SMTC when `snap_track_sig != ext_track_sig`); simplify `decide_cc_policy` (drop `is_tts` parameter); simplify `should_upgrade_ref_cc`, `save_warped_override`, `current_query_override_key`, `DspRunInput` (drop `is_tts`), `apply_youtube_captions` (drop `Some("tts")` badge arm).
  - `state/events.rs`: remove TTS showcase interruption branch, TTS caption bypasses, and `tts:` prefixes.
  - `state/remote.rs`: remove `is_tts` checks in `build_diagnostics` and `build_remote_state`.
  - Remove any unit tests specifically testing TTS preemption/badge paths; update remaining tests to match simplified signatures.

---

### 6.2 Remove AI Song ID, Vision OCR, AI Tracklist & DPAPI

#### Config & Dependencies (`native/Cargo.toml`, `native/src/config.rs`)
- **`native/Cargo.toml`:** Remove `Win32_Security` and `Win32_Security_Cryptography` from `windows` features.
- **`native/src/config.rs`:**
  - Delete `AiProvider`, `AiConfig`, `is_local_ai_url`, `DPAPI_PREFIX`, `protect_secret_dpapi`, `unprotect_secret_dpapi`, and `AppConfig::ai_config()`.
  - Remove fields from `AppConfig`: `ai_provider`, `ai_api_key`, `ai_model`, `ai_base_url`, `ai_auto_verify`, `ai_send_images`.
  - Remove DPAPI encrypt/decrypt steps in `save_config` / `load_config` and unused `base64` / `LocalFree` / `Crypt*` imports.
  - **Backward compatibility requirement:** `AppConfig` retains `#[serde(default)]` (and must NOT add `deny_unknown_fields`). Add a unit test verifying that a legacy v0.5.0 `native_config.json` containing `"ai_provider": "gemini"`, `"ai_api_key": "dpapi:..."`, `"ai_model": "..."`, `"ai_send_images": true` loads cleanly with all retained user settings intact.

#### Metadata & Resolver (`native/src/providers/metadata.rs`, `native/src/providers/resolver.rs`, `native/src/lyrics.rs`)
- **`providers/metadata.rs`:**
  - Remove from `TrackContext`: `chapters`, `local_tracklist`, `preferred_language`, `preferred_providers`, `search_keywords`, `thumbnail_url`, `video_frame_jpeg`.
  - Remove from `ResolvedTrack`: `search_keywords`, `ai_reason`, `ai_ocr_text`, `is_non_music`.
- **`providers/resolver.rs`:**
  - Delete all Stage C AI / Vision / Tracklist / Model-listing code: `AiImagePart`, `is_youtube_or_soundcloud_track`, `model_likely_supports_vision`, `extract_clean_yt_video_id` (if unused), `is_allowed_thumbnail_url`, `detect_image_mime`, `sanitize_inline_image_b64`, `sanitize_inline_jpeg_b64`, `fetch_youtube_thumbnail_image`, `is_valid_gemini_model_slug`, `validate_ai_base_url`, `verify_ai_endpoint_dns`, `call_llm_json_multimodal`, `resolve_with_ai`, `extract_tracklist_with_ai`, `list_ai_models`, AI JSON response structs, and AI prompt builders.
  - **Keep intact:** Stage A (`resolve_local`: manual query override → YouTube Content ID → description credits & keywords → smart title parser), Stage B (`resolve_local_and_catalog`: iTunes VN + global + Deezer search + 30-day `resolve_cache`), and `read_response_text_bounded` (still used by `updater.rs` and catalog fetch).
- **`lyrics.rs`:**
  - Remove `ai_reason`, `ai_ocr_text` from `MatchedLyrics` and `MatchOutcome`; remove `resolved_keywords` and `is_non_music` from `MatchOutcome` / `MatchedLyrics`. (Existing `lrc_cache/*.json` files containing those fields must continue deserializing cleanly via serde default unknown-field ignoring.)
  - Remove `ai_tried` from `DiskCacheEntry` (and remove `ai_ready` cache bypass logic in `load_cached`).
  - Simplify `LyricsFetcher`: remove `ai_http_client`, `should_run_proactive_ai`, `should_abort_online_search_for_youtube_cc`, `extract_tracklist_with_ai`, `list_ai_models`, and the `force_ai` / `ai_cfg` parameters on `match_track_with_context`.
  - Lookup pipeline becomes a single clean flow: **Tier 0 (manual `.lrc` override)** → **Tier 1 (disk cache)** → **Stage A+B (`resolve_local_and_catalog`)** → **Progressive Multi-Provider Race (AMLL, LRCLIB, NetEase, Kugou, QQ)**.
  - Remove `resolved_keywords` queries in `run_provider_race` (which only existed for AI-generated search keywords).

#### HTTP Bridge (`native/src/bridge_http.rs`)
- Remove routes: `POST /ai-tracklist`, `POST /ai-models`. Remaining 5 routes: `GET /health`, `GET /state`, `GET /diagnostics`, `POST /update`, `POST /control`.
- Remove structs & constants: `LocalTracklistEntry`, `AiTracklistChapter`, `AiTracklistRequest`, `AiTracklistItem`, `AiTracklistResponse`, `AiModelsRequest`, `AiModelsResponse`, `MAX_CONCURRENT_AI_JOBS`, `MAX_AI_TRACKLIST_BODY_BYTES`, `AI_REQUEST_DEADLINE`.
- Remove `shared_ai_config` from `BridgeDeps` and `main.rs`.
- Remove dead fields from `ExtensionMediaPacket`: `chapters`, `local_tracklist`, `preferred_language`, `preferred_providers`, `search_keywords`, `thumbnail_url`, `video_frame_jpeg`. (Existing extension packets that omit or send extra JSON fields are tolerated because `ExtensionMediaPacket` has `#[serde(default)]`.)
- Remove dead fields from `AppRemoteState`: `resolved_keywords`, `ai_reason`, `ai_ocr_text`, `ai_provider`, `ai_model`, `ai_base_url`, `ai_has_api_key`, `ai_auto_verify`, `ai_send_images`.
- Remove dead fields from `RemoteControlPatch`: `ai_provider`, `ai_api_key`, `ai_model`, `ai_base_url`, `ai_auto_verify`, `ai_send_images`, `video_frame_jpeg`.
- Remove `allowVideoFrame` from `build_update_response_json` (keep `ok`, `hasCaptions`, `preferredCcLang`).
- Keep `requires_extension_origin_for_control` hardening for file-mutating/browser-launching actions (`save_warped_override`, `clear_override`, `clear_cache`, `open_data_dir`, `open_release`, `override_query_*`, etc.).

#### State & Extension AI Removal
- **`native/src/state/`:** Remove `shared_ai_config`, `apply_ai_config_patch`, `resolved_keywords`, `ai_reason`, `ai_ocr_text`, `trigger_ai_identify` action, `force_ai` parameter on `trigger_async_lyrics_lookup`, `not_found_status_hint(is_non_music)` non-music AI branch, and `got_new_frame` / `got_new_thumb` checks in `classify_ext_meta_upgrade`.
- **`youtube-extension/injected.js`:** Remove `thumbnailUrl` extraction from `VIDEO_META` (keep `chapters`, `musicAttribution`, `musicAttributions`, `description`, `keywords`, `category` because `content.js` uses them for local mix tracklist parsing and Content ID / music detection).
- **`youtube-extension/content.js`:**
  - Remove all `<video>` frame capture code (`frameCanvas`, `lumaCanvas`, `sentFrameForKey`, `bridgeAllowsVideoFrame`, `frameRetryForKey`, `frameRetryTimer`, canvas capture functions, `CAPTURE_VIDEO_FRAME` message handler).
  - Remove AI tracklist extraction calls (`/ai-tracklist`, `aiExtracted`, `EXTRACT_AI_TRACKLIST` message handler, `effectivePrefLang`, `effectivePrefProviders`, `effectiveSearchKeywords`, `effectiveThumbnailUrl`, `chapters`/`localTracklist` fields on bridge `/update` payload).
  - **Keep intact:** Local mix/album tracklist parsing from YouTube description timestamps, Chapters, and `musicAttributions`, plus user manual track selection (`SELECT_TRACKLIST_ITEM`, `GET_TRACKLIST_STATE`)!
- **`youtube-extension/popup.html` & `popup.js`:**
  - In Tab `Cài đặt`: remove the entire AI accordion (`AI nhận diện bài & chọn nguồn`, `#ic-bot` if unused) and its event handlers/preset table.
  - In Tab `Nhạc`: remove `#appAiPlanBox`, the "Dùng AI nhận diện" button, and the "AI tách list nhạc" button (keep local tracklist card when a mix/album has local timestamps/chapters, keep manual "Sửa tên bài" query override, keep 1-click candidate switcher, keep offset/Remix/Tap-Sync controls).

---

### 6.3 Slim `updater.rs` (Check & Open Release Only)

- **Keep in `native/src/updater.rs` (~120–160 LOC prod):**
  - `GITHUB_REPO`, `CURRENT_VERSION`, `parse_semver`, `is_newer_version`.
  - `ReleaseInfo` simplified to `{ version, tag_name, html_url, notes }` (drop `asset_name`, `download_url`, `is_zip`, `sha256_url`).
  - `is_allowed_release_page_url(url: &str) -> bool`: validates strict `https://github.com/AcAndie/Float_Lyric/releases/...` (no credentials, no non-443 port, no traversal).
  - `parse_github_release_json(json_str, current_version)`: skips draft/prerelease, compares semver, validates `html_url` (falling back to `https://github.com/AcAndie/Float_Lyric/releases/latest`), extracts concise 5-line `notes`.
  - `check_latest_release()`: single GET to GitHub `releases/latest` bounded by `MAX_API_JSON_BYTES`.
  - `UpdateStage`: `Idle`, `Checking`, `UpToDate`, `Available`, `Error` (remove `Downloading`, `ReadyToRestart`).
  - `UpdateStatus`: `{ stage, current_version, latest_version, release_url, release_notes, message }` (remove `extension_updated`, `can_self_update`).
  - `UpdateEvent`: `CheckDone(Result<Option<ReleaseInfo>, String>)` (remove `InstallDone` and `InstallOutcome`).
- **Delete from `native/src/updater.rs`:**
  - `sha256_hex`, `parse_sha256sums_for_asset`, `verify_payload_sha256`, `crc32_ieee`, `read_u16_le`, `read_u32_le`, `ExtractedZipEntry`, `sanitize_zip_entry_path`, `extract_zip_entries`, `build_download_client`, `download_and_install_release`, `write_file_atomic`, `classify_release_entry`, `rollback_exe_swap`, `apply_extension_files_in_place_with_rollback`, `rollback_in_place_ext`, `cleanup_old_exe_on_startup`, `old_exe_path`, `new_exe_path`, `failed_exe_path`, `is_current_exe_dir_writable`, `is_allowed_release_asset_url`, `is_allowed_download_url`.
- **`native/src/main.rs`:**
  - Remove `updater::cleanup_old_exe_on_startup()` call and `--relaunch` retry loop; keep standard single-instance mutex check (`CreateMutexW` + `WM_SHOW_EXISTING` to existing window).
- **Opening the Release Page:**
  - **Tray Menu:** When `Available`, top item `⬆ Có bản mới vX.Y.Z (Mở GitHub)` (`CMD_OPEN_RELEASE`) opens the validated `release_url` via `ShellExecuteW` (existing `WindowAction::OpenUrl` or `OpenReleaseUrl` validated by `is_allowed_release_page_url`).
  - **Popup (`popup.html` / `popup.js`):** Remove `btnInstallUpdate` ("Cập nhật 1-click") and `btnReloadExt` ("Nạp lại Extension"). When `stage === "available"`, the banner displays release version, notes, and a single `"Mở trang tải (GitHub)"` button that opens `releaseUrl` directly via `chrome.tabs.create` (after validating `https://github.com/AcAndie/Float_Lyric/releases/`). Remove `install_update` remote action from `state/remote.rs`.
  - **Scripts & Docs:** Keep `SHA256SUMS.txt` generation in `scripts/package-release.ps1` (still useful for manual integrity verification), and update the embedded release guide text & `README.md` to reflect manual download from GitHub Releases rather than 1-click self-update.

---

### 6.4 Slim Win32 Tray Menu (`native/src/menu.rs` + `native/src/state/menu_actions.rs`)

Reduce `menu.rs` from 72 `CMD_*` constants to a focused set covering immediate desktop controls + desktop-only SMTC filtering:

| Position | Label / Submenu | Command ID(s) |
|---|---|---|
| Header | `<Song Title> [<Badge>]` (grayed) | — |
| *(if update available)* | `⬆ Có bản mới vX.Y.Z — Mở trang tải` | `CMD_OPEN_RELEASE` |
| Quick toggles | `Khóa xuyên chuột & Ẩn khung (Ctrl+Alt+L)` | `CMD_TOGGLE_LOCK` |
| | `Hiện khung lời nhạc (Ctrl+Alt+H)` | `CMD_TOGGLE_VISIBLE` |
| | `Phát / Tạm dừng nhạc` | `CMD_TOGGLE_PLAY` |
| | `Chạy thử hiệu ứng lời nhạc` | `CMD_TOGGLE_SHOWCASE` |
| Submenu 1 | **Kiểu hiển thị lời**: Kinetic / Soft Scroll / Karaoke + separator + `Hiện dòng dịch / phiên âm` | `CMD_MODE_KINETIC`, `CMD_MODE_SCROLL`, `CMD_MODE_KARAOKE`, `CMD_TOGGLE_TRANSLATION` |
| Submenu 2 | **Ghim góc màn hình**: BR / BL / TR / TL | `CMD_CORNER_BR/BL/TR/TL` |
| Submenu 3 | **Đồng bộ nhanh**: current offset/rate (grayed), `-1.00s`, `-0.10s`, `0.00s`, `+0.10s`, `+1.00s`, separator, `Neo nhịp (Ctrl+Alt+T)`, *(conditional when `anchors_count > 0 \|\| (lyric_rate - 1.0).abs() >= 0.01`)* `Xóa điểm neo & đặt lại 1.00x`, `Tìm lại lời bài này`, *(conditional)* `Xóa file .lrc cục bộ` | `CMD_OFFSET_M1000/M100/ZERO/P100/P1000`, `CMD_REMIX_TAP_SYNC`, `CMD_REMIX_CLEAR_ANCHORS`, `CMD_REFETCH_LYRICS`, `CMD_CLEAR_OVERRIDE` |
| Submenu 4 | **Nguồn nhạc SMTC**: `Tự động`, dynamic `Ghim: <App>`, `Bỏ qua nguồn hiện tại`, `Xóa danh sách bỏ qua` | `CMD_SMTC_AUTO`, `CMD_SMTC_PIN_BASE..MAX`, `CMD_SMTC_BLOCK_CURRENT`, `CMD_SMTC_CLEAR_BLOCKED` |
| Footer | `Mở thư mục dữ liệu & nhật ký` | `CMD_OPEN_DATA_DIR` |
| | `Kiểm tra cập nhật (vX.Y.Z)` | `CMD_CHECK_UPDATE` |
| | `Thoát Float Lyric` | `CMD_QUIT` |

*(Architect call: `CMD_REMIX_CLEAR_ANCHORS` is kept conditionally in Submenu 3 — visible only when anchors or a non-1.00x tempo rate are active — so desktop-only users without the Chrome Extension can always undo an accidental `Ctrl+Alt+T` Tap-Sync without hand-editing `native_config.json`, while keeping the default menu uncluttered. Similarly, Submenu 4 `Nguồn nhạc SMTC` is kept because SMTC app pinning/blocking is desktop-only and does not exist in the Extension Popup.)*

**Removed from Tray Menu (still fully available in Extension Popup & `native_config.json`):**
Theme presets, Font scale presets, Float speed presets, Backdrop opacity presets, FX toggle, ±5s / ±0.25s offset presets, Remix rate presets, Auto-sync CC/Audio toggles, Resync CC, Save Remix `.lrc`, 5 Provider toggles, 9 Overlay Behavior toggles (Auto-hide, Hover-fade, Header, Topmost, Fullscreen hide, Exclude capture, Low-RAM, Autostart, Auto-check updates), and Clear cache.

`MenuSnapshot` shrinks accordingly to only the fields actually rendered by the slim menu (no full `AppConfig` clone required if only the few needed flags are copied — builder's choice).

---

### 6.5 Decompose `AppState` & Split `process_incoming_events`

#### Sub-Struct Decomposition of `AppState` (`native/src/state/`)
Replace the 129 flat fields on `AppState` with 5 cohesive owned sub-structs plus the core runtime handles & channels:

```
AppState
├── Core handles: hwnd, hinstance, cfg, visible, renderer, pacer, clock,
│                 start_instant, last_frame_instant, rt, _rt_shutdown,
│                 fetcher, smtc_ctrl, audio_ctrl, shared_vocal_energy
├── Channels & shared bridges: smtc_rx, dsp_rx, ext_rx, control_rx, diag_rx,
│                              lyrics_tx, lyrics_rx, notice_rx, update_tx, update_rx,
│                              active_caption_video, preferred_cc_lang
├── track: TrackSessionState
│     (title, artist, sig, resolved_*, matched_*, current_track_ctx,
│      bubbles, lines, candidate_pool, candidate_cc_scores, active_candidate_idx,
│      user_picked_candidate, has_online_lyrics, source_badge, status_hint,
│      has_manual_override, is_live_wall_mode, live_seq, last_live_caption,
│      current_offset_ms, current_time_map, current_version_kind,
│      is_reference_fallback, reference_orig_duration, ref_cc, cc_fetch_state,
│      pending_fallback_cc, pending_provider_sync_hint, sync_status_badge,
│      last_auto_aligned_key, suppress_cc_for_video, plain_upgraded_by_cc,
│      lookup_token, active_lookup_handle, lookup_in_flight, lookup_started_at)
│     -> owns `reset_lyric_state(clear_ref_cc: bool)` & `cancel_active_lookup()`
├── dsp: DspSessionState
│     (capture_state, track_gen, active_session_key, cc_grace_started_at,
│      grace_timer_armed, session_time_map, pause_hold_sec, plain_pos,
│      visual_offset_bias_sec, last_lock_kind, last_clock_sync,
│      word_cache_key, word_cache_complete, learned_from_cache,
│      applied_word_timings, eligible_line_count, learned_confidences,
│      session_learned_words, session_audible_sec, worker_audible_sec,
│      word_attempt_recorded)
│     -> owns `reset_session()` & `reset_word_cache_state()`
├── source: SourceArbitrationState
│     (last_ext_update, last_ext_video_id, ext_driving, browser_bg_protected,
│      browser_bg_protected_sig, browser_bg_protected_title, active_ext_tab_id,
│      active_ext_playing_at, ext_has_captions, ext_cc_user_enabled, was_in_ad,
│      latest_smtc_snapshot, current_smtc_app_id, menu_smtc_apps,
│      playback_stopped, showcase_active, showcase_prev_video_id, showcase_prev_sig)
├── ui: OverlayUiState
│     (paused_since, pause_fade_timer_armed, idle_poll_timer_armed,
│      config_save_pending, paused_fade_alpha, hover_dim_alpha, last_fs_check,
│      in_fullscreen_app, fullscreen_hidden, in_size_move, was_idle_trimmed,
│      toast_text, toast_until, autostart_enabled)
└── updater: UpdateCheckState
      (status, pending_release, user_initiated, startup_abort)
```

**Design invariant:** Every track transition, Showcase toggle, or playback stop resets `self.track` and `self.dsp` through their dedicated reset methods instead of ad-hoc field clearing scattered across `mod.rs` and `events.rs`. This directly prevents state-leak bugs and lets Project 2 replace/upgrade `DspSessionState` cleanly.

#### Splitting `process_incoming_events` (`native/src/state/events.rs`)
Split the single 1,021-line `process_incoming_events(&mut self)` into a concise dispatcher (~20 lines) calling 8 private methods in the **exact same priority order**:
1. `drain_notices(&mut self)`
2. `drain_dsp_events(&mut self)`
3. `drain_update_events(&mut self)`
4. `drain_diagnostics_requests(&mut self)`
5. `drain_control_requests(&mut self, actions: &mut Vec<WindowAction>)`
6. `drain_lyrics_ready(&mut self, actions: &mut Vec<WindowAction>)`
7. `drain_extension_packets(&mut self, actions: &mut Vec<WindowAction>)`
8. `drain_smtc_events(&mut self, actions: &mut Vec<WindowAction>)`

Within `drain_extension_packets`, extract logical sub-helpers (e.g., `handle_ext_ad_state`, `handle_ext_track_change_or_meta_upgrade`, `handle_ext_captions`) so no individual function in `state/events.rs` exceeds ~180 lines.

---

## 7. What Is Left to the Builder

- Exact file placement of the new state sub-struct definitions (either inside `native/src/state/mod.rs` or in a new `native/src/state/types.rs` submodule).
- Whether `MenuSnapshot` stores individual fields or keeps a lightweight subset struct instead of cloning `AppConfig`.
- Exact pruning of unused CSS selectors in `youtube-extension/popup.css` and unused SVG `<symbol>` entries in `youtube-extension/popup.html`.
- Updating `README.md` and `scripts/package-release.ps1` user-facing copy to accurately match the trimmed feature set.
- Ordering of implementation tasks and commits (to be specified in the Project 1 implementation plan after this spec is approved).
