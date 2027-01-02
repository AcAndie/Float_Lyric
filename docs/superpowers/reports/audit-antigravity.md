# Báo cáo Kiểm tra Toàn diện Float Lyric v0.6.0 (Antigravity)

[Đối chiếu độc lập, thứ tự sửa và kế hoạch tách file](../plans/2027-01-02-stabilization.md) · [Kiểm chứng và review sau Đợt 0–1](2027-01-02-stabilization-milestone1.md)

- **Ngày kiểm tra:** 2027-01-02
- **Mốc Git kiểm tra:** `5b02a10` (`feat: release Float Lyric v0.6.0`, nhánh `main`, cây làm việc sạch trước khi thêm test tái hiện)
- **Tài liệu liên kết:** [Mục lục kỹ thuật](../../README.md) · [README gốc](../../../README.md) · [Ghi chú v0.6.0](../../releases/v0.6.0.md)
- **Phạm vi:** Toàn bộ ứng dụng Rust tại `native/` (`v0.6.0`), tiện ích Chrome/Edge tại `youtube-extension/` (`v1.7.0`), bộ kiểm thử `tests/` và script đóng gói `scripts/package-release.ps1`.
- **Ràng buộc tuân thủ:** Không sửa mã chạy (runtime); chỉ thêm test tái hiện cô lập (`native/src/audit_repro.rs`, `#[cfg(test)] mod audit_repro;` trong `native/src/main.rs`, 3 hàm `#[test]` trong `#[cfg(test)] mod tests` của `native/src/audio_capture.rs`, và `tests/audit-repro.cjs`); không nới/xóa/bỏ qua test cũ; không động vào `%APPDATA%\FloatLyric`; không đưa lời bài hát thật hay log người dùng vào tài liệu.

---

## 1. Xác nhận tự động (`ĐÃ CHẠY`)

> Toàn bộ kết quả dưới đây tách biệt với phần kiểm tra thủ công (`CẦN NGƯỜI THỬ` ở Mục 5).

### 1.1. Kiểm tra baseline trước khi thêm test tái hiện — `ĐÃ CHẠY`

| Lệnh | Kết quả | Chi tiết output |
|---|---|---|
| `git status -sb` & `git log -1 --oneline` | Pass | `## main`, `5b02a10 feat: release Float Lyric v0.6.0`, working tree sạch |
| `cargo test` (trong `native/`) | Pass (exit 0) | `test result: ok. 222 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.91s` *(Lưu ý: `README.md:111` ghi `182 tests`)* |
| `cargo clippy --all-targets -- -D warnings` (trong `native/`) | Pass (exit 0) | `Finished dev profile ...` — 0 cảnh báo |
| `node --check` trên 6 file `youtube-extension/*.js` & 3 file `tests/*.cjs` (`Node v24.15.0`) | Pass (exit 0) | Không lỗi cú pháp |
| `node tests/feedback.cjs` | Pass (exit 0) | `Feedback snapshot, privacy, report format & UI bindings passed.` & `Feedback editor save, copy, batch copy and delete workflow passed (mocked browser).` |
| `node tests/playback-clock.cjs` | Pass (exit 0) | `Playback checks passed` |
| `node tests/tracklist-cc.cjs` | Pass (exit 0) | `Tracklist CC checks passed` |
| Kiểm tra dung lượng gói phát hành (`Get-Item float-lyric.exe, dist\FloatLyric-v0.6.0-win64.zip`) | Pass (exit 0) | `float-lyric.exe = 2,418,688 bytes (2.31 MiB)` *(README ghi `~2.28 MiB`)*; `FloatLyric-v0.6.0-win64.zip = 1,327,686 bytes (1.27 MiB)` |

### 1.2. Chạy bộ test tái hiện lỗi sau khi thêm — `ĐÃ CHẠY`

Các tệp test tái hiện mới thêm (mỗi test khẳng định **hành vi lỗi hiện tại** trên commit `5b02a10` để chứng minh chắc chắn mà không sửa mã chạy):
- `native/src/audit_repro.rs` (17 unit test Rust `repro_*`, gắn qua `#[cfg(test)] mod audit_repro;` ở cuối `native/src/main.rs`)
- `native/src/audio_capture.rs` (3 unit test Rust `repro_dsp1_*`, `repro_dsp2_*`, `repro_dsp5_*` bổ sung trong `#[cfg(test)] mod tests`)
- `tests/audit-repro.cjs` (11 kịch bản tái hiện JS thực thi trực tiếp mã trong `youtube-extension/`)

| Lệnh | Kết quả | Chi tiết output |
|---|---|---|
| `cargo test repro_ -- --nocapture` (trong `native/`) | Pass (exit 0) | `test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 222 filtered out; finished in 0.09s` |
| `cargo test` (trong `native/`) | Pass (exit 0) | `test result: ok. 242 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.96s` (222 test cũ giữ nguyên + 20 test tái hiện) |
| `cargo clippy --all-targets -- -D warnings` (trong `native/`) | Pass (exit 0) | `Finished dev profile ...` — 0 cảnh báo |
| `node --check` (tất cả 10 file `.js`/`.cjs`) + 4 file `tests/*.cjs` | Pass (exit 0) | Toàn bộ 3 bộ test cũ + `All JS audit reproduction checks confirmed.` |

---

## 2. Danh sách lỗi xếp theo mức độ nghiêm trọng

### MỨC NGHIÊM TRỌNG (CRITICAL)

#### C1. AMLL TTML có bản dịch `x-translation` (như `zh-Hans`) bị từ chối cứng (-900 điểm) trước khi bộ lọc `xml:lang` chạy — `ĐÃ CHẠY`
- **Vị trí:** `native/src/providers/metadata.rs:227-264` (`strip_lyric_markup`), `:267-318` (`detect_script_lang`), `:834-914` (`lyric_language_penalty`), `:1379-1467` (`score_lyric_candidate`); `native/src/providers/amll.rs:463-474`.
- **Nguyên nhân:** Kho AMLL TTML DB thường đính kèm `<span ttm:role="x-translation" xml:lang="zh-Hans">...</span>` trong từng dòng lời Việt/Anh/Pháp. `lrc.rs:1596-1628` có cơ chế chọn `xml:lang` hợp lệ khi parse, nhưng `amll.rs:463` chấm điểm bằng `score_lyric_candidate` trên XML thô **trước** khi parse. `strip_lyric_markup` chỉ bỏ `<...>` nhưng giữ nguyên nội dung bên trong thẻ `x-translation`/`x-roman`, khiến `detect_script_lang` nhận diện bài hát tiếng Việt/Anh thành `ScriptLang::Chinese` (khi Hán tự >= 25% hoặc có >= 2 ký tự Kana/Hangul) và phạt `-900`/`-880`, đánh rớt xuống dưới ngưỡng `420` (`None`).
- **Tái hiện (`ĐÃ CHẠY`):** `cargo test repro_b1_ -- --nocapture` (`native/src/audit_repro.rs:36`):
  ```text
  [REPRO B1] detected=Chinese penalty=900 score=None
  test audit_repro::repro_b1_amll_ttml_with_zh_translation_is_hard_rejected_before_xml_lang_filter ... ok
  ```

#### C2. `VocalPauseGate` chặn nhầm đoạn intro MV dài trước khi `IntroLock` chạy, phá khóa ±30s và ghi đè offset sai vĩnh viễn cho lần nghe sau — `ĐÃ CHẠY`
- **Vị trí:** `native/src/audio_capture.rs:1004-1036`, `:1083-1112`; `native/src/dsp_sync.rs:690-707` (`reset_for_seek`); `native/src/state/mod.rs:2656`.
- **Nguyên nhân:** Trong `ActiveDspRuntime::process_vocal_frame`, `pause_gate.update(...)` chạy ngay cả khi `aligner.is_aligned() == false`. Với MV có intro không lời dài hơn bản studio (ví dụ +18s) và câu 1 dài >= 2.8s:
  1. Ở giây 4.8 (`PAUSE_GATE_ENGAGE_SEC = 2.8s`), `VocalPauseGate` tưởng đây là DJ drop và kích hoạt `HoldAt`.
  2. Khi ca sĩ vào hát ở giây 20.2, `PauseGate` nhả `Release { drop_anchor: Some((4.8, 20.0, 4.8)) }` (neo tạm theo phiên), đồng thời gọi `aln.reset_for_seek(-15.2, 20.0)`.
  3. `reset_for_seek` thấy `new_media_t = 20.0 > 5.0` nên tắt `started_near_beginning = false`, **hủy hoàn toàn `IntroLock` ±30s**.
  4. Sau đó `MidRefinement` trừ `drop_shift_sec` nên khóa ra `offset_sec ≈ 0.0s` (`Verified`) và lưu `offset_ms = 0` với nguồn `AutoSyncSource::AudioDsp`. Từ lần phát thứ 2, DSP khởi chạy ngay ở chế độ `MidRefinement` (±4s quanh `0s`), không bao giờ khóa lại được lệch -18s nữa.
- **Tái hiện (`ĐÃ CHẠY`):** `cargo test repro_dsp1_ -- --nocapture` (`native/src/audio_capture.rs:2017`):
  ```text
  [REPRO DSP-1] premature_drop=true locks=[DspLockUpdate { offset_sec: -1.7763568394002505e-15, confidence: 0.97291905, kind: Verified }] persisted_offset_ms=0
  test audio_capture::tests::repro_dsp1_pause_gate_hijacks_mv_intro_before_intro_lock_and_corrupts_offset ... ok
  ```

---

### MỨC CAO (HIGH)

#### H1. Quảng cáo YouTube > 5.2s (và tab YouTube tạm dừng > 5.2s) làm hết hạn watchdog -> SMTC cướp quyền trong quảng cáo & làm hỏng chức năng "Ghi nhận góp ý" — `ĐÃ CHẠY` (JS) + `CHỈ ĐỌC MÃ` (Rust `tick_and_render`)
- **Vị trí:** `youtube-extension/content.js:808-817`, `:952-964`; `native/src/state/mod.rs:76`, `:2024-2088`; `native/src/state/events.rs:819-862`; `native/src/state/remote.rs:265-272`; `youtube-extension/feedback-core.js:58-67`.
- **Nguyên nhân:** Khi đang xem quảng cáo (`isAd: true`, `isPlaying: false`, `position: 0`) hoặc đang tạm dừng (`isPlaying: false`), `content.js:952-964` chặn gửi mọi gói heartbeat 1.8s sau gói đầu tiên (`!state.isPlaying && stateKey === lastSentKey`). Sau `EXT_WATCHDOG_MS = 5200ms`:
  - **Trong quảng cáo:** `tick_and_render` và `drain_smtc_events` thấy `ext_is_fresh == false`, trong khi SMTC của trình duyệt vẫn báo `is_playing: true` (vì `<video>` đang chạy quảng cáo!). App tự tắt `ext_driving` và để SMTC tiếp quản: hoặc tua/chạy lời theo đồng hồ quảng cáo, hoặc xóa lời hiện tại để tìm lời cho tên quảng cáo.
  - **Khi tạm dừng để góp ý:** Người dùng tạm dừng video > 5.2s rồi mở popup -> `GET /state` đánh thức `tick_and_render` -> xóa `ext_driving = false`, `active_ext_tab_id = None` -> `feedbackContext` trả `videoId: ""`, `tabId: null` -> bấm **Ghi nhận góp ý** bị `feedback-core.js:64` loại bỏ toàn bộ trạng thái native (`native: null`).
- **Tái hiện (`ĐÃ CHẠY`):** `node tests/audit-repro.cjs` (`[REPRO JS-1b]`, `[REPRO JS-2c]`):
  ```text
  [REPRO JS-1b] ad packets sent over 4 heartbeats (>5.4s)= 1
  [REPRO JS-2c] Paused YT after >5.2s watchdog -> native= null
  ```
- **Kiểm chứng thực tế thêm:** `CẦN NGƯỜI THỬ` (xem Mục 5.2 & 5.3).

#### H2. Thanh trượt bù trễ (`#appOffsetRange`) và nút đặt lại `0.00s` (`#btnOffReset`) trong Popup bỏ qua reset Audio DSP và bị `dsp.session_time_map` đè vô hiệu hóa — `CHỈ ĐỌC MÃ`
- **Vị trí:** `youtube-extension/popup.js:990-998`; `native/src/state/remote.rs:333-360` (`patch.offset_ms`); đối chiếu `native/src/state/mod.rs:1413-1433` (`adjust_offset`), `:849-858` (`effective_lyric_time`), `:1091-1205` (`refresh_audio_dsp_state`).
- **Nguyên nhân:** Khác với `adjust_offset()` (dùng cho phím tắt, Tray Menu và nút `±0.1s/±0.5s/±1s/±5s`), nhánh `patch.offset_ms` trong `apply_remote_control` **không** gọi `flush_dsp_word_cache()`, `reset_dsp_word_cache_state()`, `reset_audio_dsp_session()`, và không hủy `alignment`. Ngoài ra `refresh_audio_dsp_state` khi `DspRunDecision::Stop` hoặc đổi chế độ **không xóa `self.dsp.session_time_map`**. Vì `effective_lyric_time()` ưu tiên `self.dsp.session_time_map.as_ref().unwrap_or(&self.track.current_time_map)`, một khi DJ drop đã tạo `session_time_map` thì kéo thanh trượt bù trễ hoặc bấm `0.00s` trên Popup **không làm dịch thời gian lời**, không hoàn tác timestamp từ DSP đã học, và khi bấm `0.00s` về identity thì worker DSP vẫn giữ nguyên `session_time_map.offset_ms` cũ.

#### H3. Audio DSP làm hỏng nặng `offset_ms` (lệch nhiều giây) trên bài Speed Up / Slowed (`lyric_rate != 1.0`) có nguồn `CrossProvider` — `ĐÃ CHẠY`
- **Vị trí:** `native/src/audio_capture.rs:790-794` (`compute_drop_shift_at`), `:820-874`, `:1080-1097` (`apply_aligner_lock_update`); `native/src/dsp_sync.rs:802` (`score_candidate`); `native/src/state/mod.rs:2650-2660`.
- **Nguyên nhân:** Bài Speed Up / Slowed được ước lượng `lyric_rate != 1.0` (ví dụ `1.25x`) gắn nguồn `AutoSyncSource::CrossProvider`, cho phép Audio DSP chạy `LiveAlign*`. Nhưng `LiveDspAligner` luôn tương quan ở tốc độ cố định `1.0x`, còn `compute_drop_shift_at(&session_time_map, at_media_t)` tính `(media_t * lyric_rate - media_t) - base_off` (bằng `+5.0s` ở `t=20s` với `1.25x`). `apply_aligner_lock_update` lấy `update.offset_sec - drop_shift_sec` nên **ngay cả khóa `Verified` 0.0s ở giây 20 cũng ghi đè `offset_ms = -5000`**, phá hỏng hoàn toàn nhịp và lưu sai vào `config.json`.
- **Tái hiện (`ĐÃ CHẠY`):** `cargo test repro_dsp2_ -- --nocapture` (`native/src/audio_capture.rs:2100`):
  ```text
  [REPRO DSP-2] 1.25x Verified(0.0s) at t=20s -> drop_shift=5.00s session_offset_ms=-5000 ev=LockUpdated { track_gen: 92, update: DspLockUpdate { offset_sec: -5.0, confidence: 0.9, kind: Verified } }
  test audio_capture::tests::repro_dsp2_speedup_lyric_rate_corrupts_offset_via_compute_drop_shift ... ok
  ```

#### H4. `YtCcPiecewise` (đoạn thoại giữa MV) hỏng nặng dưới nhiễu ASR/CC bình thường +0.10s: `lyric_to_media` nhảy ngược 42 giây và bị `validate()` từ chối — `ĐÃ CHẠY`
- **Vị trí:** `native/src/align.rs:1502-1510`; `native/src/clock.rs:319-336` (`lyric_to_media`); `native/src/alignment_quality.rs:119` (`validate`).
- **Nguyên nhân:** Neo đầu đoạn sau thoại đặt tại `a2 = (p.t_media, rate * p.t_media + run_offset)`. Chỉ cần câu đầu sau đoạn thoại xuất hiện trễ `+0.10s` so với median đoạn (xảy ra ~50% bài thực tế), `p.t_lyric < a2.lyric_sec`, làm `lyric_to_media(p.t_lyric)` rơi vào đoạn `[a1, a2)` của khoảng thoại trước đó và ánh xạ ngược lại **toàn bộ chiều dài đoạn thoại** (`51.0s` thay vì `93.0s`, sai 42s!). Kết quả: `validate()` bác bỏ `YtCcPiecewise` và `export_warped_lrc` xuất câu đó sớm 42 giây vào giữa đoạn thoại.
- **Tái hiện (`ĐÃ CHẠY`):** `cargo test repro_align_piecewise -- --nocapture` (`native/src/audit_repro.rs:146`):
  ```text
  [REPRO ALIGN-4] align_res_is_none=true | lyric_to_media(46.0)=51.00s (expected ~93.0s)
  test audit_repro::repro_align_piecewise_dialogue_break_breaks_under_100ms_jitter ... ok
  ```

#### H5. `alignment_quality::validate()` loại sai bài khớp chuẩn 0.00s chỉ vì 1 dòng đệm (`"Oh"`) nằm trong đoạn nhạc dạo > 20s; `exact_repeated_blocks()` loại sai điệp khúc có ad-lib — `ĐÃ CHẠY`
- **Vị trí:** `native/src/alignment_quality.rs:84-92` (`hole = true`); `native/src/align.rs:1521-1523`, `:1633-1686` (`exact_repeated_blocks`).
- **Nguyên nhân:**
  1. `validate()` đánh dấu `hole = true` (`Partial`) nếu hai mốc khớp cách nhau `> 20s` và `b.index > a.index + 1` (chỉ số dòng thô trong `lines`, bao gồm cả câu đệm ngắn không đặc trưng như `"Oh"`, `"[Music]"`, credit hoặc 1 câu bị ASR bỏ sót), bác bỏ hoàn toàn cả bài khớp 0.00s!
  2. `exact_repeated_blocks()` thấy 1 cụm 3 câu lặp 2 lần trong CC nhưng chỉ khớp đúng y hệt 1 lần trong LRC (do điệp khúc 2 trong LRC có thêm từ ad-lib như `"yeah"`), lập tức hủy bỏ kết quả `YtCcVerified` (mất word-level TTML/YRC/KRC, ép rơi xuống `HybridCc`).
- **Tái hiện (`ĐÃ CHẠY`):** `cargo test repro_align_validate repro_align_exact -- --nocapture` (`native/src/audit_repro.rs:196,220`):
  ```text
  [REPRO ALIGN-5] exact_0s_error_with_Oh_filler_res=None
  [REPRO ALIGN-6] exact_0s_error_chorus_adlib_res=None
  ```

#### H6. Hybrid CC: Tắt "Tự căn CC" sau khi chỉnh tay gây lệch `current_offset_ms` với `current_time_map`; hit cache CC v2 trên Hybrid gây dịch kép; nút "Đặt lại" & "Lưu .lrc" bị vô hiệu hóa — `ĐÃ CHẠY` (Menu/Popup) + `CHỈ ĐỌC MÃ` (State)
- **Vị trí:** `native/src/state/mod.rs:1346-1369` (`set_auto_sync_with_cc`), `:264-284` (`reset_track_time_anchors`); `native/src/state/alignment.rs:193-213` (`enqueue_alignment` cache hit); `youtube-extension/popup.js:450-455`; `native/src/menu.rs:51-53`.
- **Nguyên nhân:**
  1. **Tắt Tự căn CC khi đang ở Hybrid CC đã chỉnh tay:** `reset_time_map_if_source_matches(..., YoutubeCc)` trả về `false` (giữ `current_time_map` đã chỉnh theo giờ video), nhưng vế `|| !self.track.cc_sources.is_empty()` vẫn đúng -> đặt `current_offset_ms = 0` **mà không reset `current_time_map`**, đồng thời nạp lại lời studio gốc (vi phạm cam kết *"khi chưa chỉnh tay"* ở `README.md:32`), làm UI hiện `0.00s` nhưng `current_time_map` vẫn áp offset/neo cũ lên lời studio! Nếu khởi động lại app sau khi chỉnh tay trên Hybrid CC, offset/neo theo giờ video cũng được nạp đè lên lời studio chưa căn.
  2. **Cache CC v2 đè lên Hybrid CC:** `enqueue_alignment` khi hit `cfg.cc_v2_time_maps` xóa `cc_sources` và áp `cached` map nhưng **không gọi `apply_online_candidate`** để khôi phục lời studio -> dịch kép 2 lần độ lệch trên dòng lời đã biến đổi sang giờ video!
  3. **Nút thoát Hybrid CC và nút Lưu `.lrc` bị khóa cứng:** Ở chế độ Hybrid CC, `current_time_map` là identity (`anchors == 0, rate == 1.0, offset == 0`), nên `popup.js:452-455` disable cả `btnResetTimeMap` lẫn `btnSaveWarpedLrc`, còn `menu.rs:51-53` (`should_show_clear_anchors`) ẩn luôn mục xóa neo trong Tray Menu -> chức năng thoát Hybrid CC (`reset_track_time_anchors`, đã có unit test) hoàn toàn không bấm được từ UI!
- **Tái hiện (`ĐÃ CHẠY`):** `cargo test repro_hybrid_cc_escape -- --nocapture` & `node tests/audit-repro.cjs` (`[REPRO JS-4b]`):
  ```text
  [REPRO MENU/CFG] show_clear_anchors_in_hybrid=false | loaded_dsp_offset_when_dsp_off=-4500ms
  [REPRO JS-4b] Hybrid CC (anchors=0, rate=1.0, offset=0) -> btnResetTimeMap.disabled= true
  ```

#### H7. `LyricTimeMap` lệch biên tốc độ (`0.62..=1.65x` so với `0.55..=1.85x`), mất điệp khúc lặp khi lưu `.lrc`, sai `lyric_to_media` ~25s và tràn mốc khi cắt verse — `ĐÃ CHẠY`
- **Vị trí:** `native/src/clock.rs:6-7,235` vs `:277,280,324,369`; `native/src/lrc.rs:1824-1874` (`export_warped_lrc`).
- **Nguyên nhân:**
  1. `LyricTimeMap` cho phép chỉnh/giải tốc độ `0.55..=1.85x`, nhưng các đoạn giữa hai neo cứng ngưỡng `0.62..=1.65x`: Nightcore `1.75x` bị coi như cắt verse (nhảy đột ngột `+2.17s` tại neo), Slowed `0.58x` bị coi như DJ drop (kẹp `-0.08s` trước neo).
  2. Neo lặp điệp khúc kèm thêm neo outro phía sau (`[(10,10),(50,50),(60,20),(80,60)]`) khiến `lyric_to_media(55.0)` trả `79.94s` thay vì `55.0s` (lệch `24.94s`!).
  3. `export_warped_lrc` chỉ duyệt mỗi dòng 1 lần nên **bỏ mất hoàn toàn lần lặp điệp khúc** khi bấm "Lưu .lrc".
  4. Khi có đoạn cắt verse nhiều câu (20 câu dồn về `49.94s`), bước đẩy chống trùng `+0.06s`/câu đẩy câu sau đoạn cắt bị trễ tới `+0.84s..+1.20s` so với neo.
- **Tái hiện (`ĐÃ CHẠY`):** `cargo test repro_clock_ -- --nocapture` (`native/src/audit_repro.rs:248,278`):
  ```text
  [REPRO CLOCK-8] 1.75x: before=77.83 at=80.00 jump=2.17s | 0.58x: before=33.12 at=33.20
  [REPRO CLOCK-9/10] media_to_lyric(55)=55.00 lyric_to_media(55)=79.94 | repeat_near_90=0 | post_cut_ts=50.84s (expected 50.00s)
  ```

#### H8. `LiveDspAligner::evaluate_mid_refinement` chết hoàn toàn ở tốc độ phát `>= 1.7x`; `sync_clock` chốt lệch trước tối đa +0.75s khi lag / tua lùi nhỏ — `ĐÃ CHẠY`
- **Vị trí:** `native/src/dsp_sync.rs:747-754,790,2218`; `native/src/audio_capture.rs:950,981-985`; `native/src/state/mod.rs:2125-2138`.
- **Nguyên nhân:**
  1. `VocalFrontEnd` chạy 50 Hz theo đồng hồ thực, nên ở `playback_rate = 2.0x` cửa sổ 20s thời gian media chỉ chứa tối đa `500` khung (`< 600` ngưỡng ở `dsp_sync.rs:790`). `evaluate_mid_refinement` không bao giờ chạy ở `>= 1.7x`! Ngoài ra đổi tốc độ phát YouTube/SMTC không gọi `sync_clock` ngay mà chờ nhịp 2s, dễ gây tràn ngưỡng nhảy `0.75s` và xóa sạch pipeline DSP.
  2. Khi không có cờ `is_seek` và `|media_t - est| <= 0.75`, `audio_capture.rs:983` ép `clock_anchor_sec = media_t.max(est)` khiến mọi độ trễ rebuffer hoặc tua lùi <= 0.75s làm đồng hồ DSP bị chốt nhanh hơn âm thanh thật mãi mãi (làm lệch khóa DSP, học từ và AlignmentMonitor).
- **Tái hiện (`ĐÃ CHẠY`):** `cargo test repro_dsp_mid_refinement repro_dsp5_ -- --nocapture`:
  ```text
  [REPRO DSP-4] mid_refinement_updates_at_2x=0
  [REPRO DSP-5] synced to 19.40s -> worker current_media_t=20.001s (latched +0.60s ahead)
  ```

#### H9. Lỗi bảo mật cầu nối `127.0.0.1:18973`: Extension khác có thể cướp ghim Origin qua `/health` hoặc `404`; lệnh xóa file `reset_time_map` bỏ qua kiểm tra Origin — `ĐÃ CHẠY` (Logic) + `CHỈ ĐỌC MÃ` (Router)
- **Vị trí:** `native/src/bridge_http.rs:330-351` (`requires_extension_origin_for_control`), `:766-769` (`origin_pin_clone.observe(orig)`), `:574-579`, `:823-828`; `native/src/state/remote.rs:654`.
- **Nguyên nhân:**
  1. `origin_pin_clone.observe(orig)` chạy trên **mọi** request có `Origin: chrome-extension://...` trước cả khi định tuyến (kể cả `GET /health`, `OPTIONS`, `404`/`400`), cho phép một extension khác ghim trước và khóa popup của Float Lyric (`403`) cho tới khi mở lại app.
  2. `action: "reset_time_map"` gọi `clear_time_anchors(true)` -> `delete_current_dsp_word_cache()` (xóa tệp cache trên đĩa) và ghi `config.json`, nhưng lại vắng mặt trong `requires_extension_origin_for_control()`. Các patch `/control` ghi `config.json` khác (`offsetMs`, `lyricRate`, `lowRamMode`, bật/tắt nguồn lời...) cũng không kiểm tra Origin pin (lệch mô tả *"mọi thao tác ghi/xóa file trên `/control`"* trong `README.md:40`).
  3. Ngoài ra, **`GET /diagnostics` ("Copy chẩn đoán (log)") có nguy cơ cao lỗi 403 trên Chrome/Edge thật** do `host_permissions` trong `manifest.json:14-18` khiến Chromium bỏ header `Origin` trên request `GET` đơn giản (`CẦN NGƯỜI THỬ`, xem Mục 5.1).
- **Tái hiện (`ĐÃ CHẠY`):** `cargo test repro_bridge_origin -- --nocapture` (`native/src/audit_repro.rs:468`):
  ```text
  [REPRO BRIDGE-4] reset_time_map_requires_origin=false | real_ext_allowed_after_rival_observe=false
  ```

#### H10. Lỗi tìm kiếm / chuẩn hóa metadata & AMLL: `is_pure_noise_segment` xóa tên bài/ca sĩ thật; AMLL bỏ sót bản ghi không dấu & NFD; `strip_known_dj_artists` hỏng trên Unicode & `named_remix_descriptor` từ chối Vinahouse — `ĐÃ CHẠY`
- **Vị trí:** `native/src/providers/metadata.rs:1044-1064`; `native/src/providers/amll.rs:210-289`; `native/src/providers/mod.rs:383-418`, `:1208-1222`.
- **Nguyên nhân:**
  1. `is_pure_noise_segment` loại bỏ mọi đoạn toàn số hoặc toàn từ thuộc danh sách nhiễu (`"co"`, `"loi"`, `"hoa"`, `"buon"`, `"hot"`, `"v"`, ...): mất sạch tên bài `"2002"`, `"22"`, `"HOT"`, `"Có Lỗi"` và tên ca sĩ `"V"`.
  2. `stream_find_top_amll_scored` chỉ chạy `folded_anchors` khi `has_accented_latin(&line)` đúng, mà hàm này trả `false` cho cả dòng ASCII không dấu (`"Lac Troi"`, `"Mo Ho"`) lẫn dòng Unicode NFD (`a\u{0323}`, `o\u{0302}`), khiến truy vấn có dấu hoặc không dấu bị bỏ qua bản ghi hợp lệ.
  3. `strip_known_dj_artists` cắt chuỗi gốc bằng byte offset của `out.to_lowercase()`, hỏng khi có ký tự đổi độ dài byte như `'İ'` (`U+0130`), và chỉ kiểm tra vị trí khớp đầu tiên -> gắn nhầm tag `{"dj"}` cho `DJ Snake`.
  4. `named_remix_descriptor` coi `"vinahouse"`, `"club"`, `"edm"` đứng trước `"remix"` là tên DJ cụ thể, khiến bản `"Remix Vinahouse"` bị đánh dấu `conflicts_named_remix = true` và bị loại!
- **Tái hiện (`ĐÃ CHẠY`):** `cargo test repro_b4 repro_b5 repro_b7 -- --nocapture`:
  ```text
  [REPRO B4] 2002=[("Anne-Marie - 2002", "Anne-Marie"), ("Anne-Marie - 2002", "")] | 22=[("Taylor Swift - 22", "Taylor Swift"), ("Taylor Swift - 22", "")] | HOT=[("SEVENTEEN - HOT", "HYBE LABELS"), ("SEVENTEEN - HOT", "")] | V=[("V - Love Me Again", "HYBE LABELS"), ("V - Love Me Again", "")] | Có Lỗi=[("Có Lỗi - Ca Sĩ Demo", "")]
  [REPRO B5] MoHo=None | LacTroi_ascii=None | LacTroi_nfd=None
  [REPRO B7] dotted_i_tags={"dj"} repeat_tags={"dj"} desc=Some("vinahouse") conflict=true
  ```

#### H11. Cache âm tính sai trên NetEase/Kugou/QQ Music (30 phút) và `resolve_cache` (30 ngày + đụng key Original/Acoustic) — `CHỈ ĐỌC MÃ`
- **Vị trí:** `native/src/providers/netease.rs:265-386` (`:386`), `native/src/providers/kugou.rs:150-294` (`:294`), `native/src/providers/qqmusic.rs:281-391` (`:391`), `native/src/lyrics.rs:1280-1285,1425-1431`; `native/src/providers/resolver.rs:669-707,725-813`.
- **Nguyên nhân:**
  1. Khi bước *search* trả HTTP 200 nhưng cả 3 lượt tải lời sau đó đều lỗi HTTP 403/429/5xx/timeout/anti-bot, NetEase, Kugou và QQ Music vẫn trả `(true, None)`, khiến `lyrics.rs` ghi `not_found: true` 30 phút (trái cam kết ở `README.md:47`).
  2. `resolve_cache` gộp `any_catalog_network_ok |= ok` (chỉ cần 1 trong iTunes VN / Deezer / iTunes Global trả mảng rỗng dù 2 nguồn kia lỗi 429/500) rồi ghi `found: false` tận **30 ngày**. Ngoài ra khóa `cat_v2|{term}|{dur_bucket}` bỏ qua `version_kind`/`query_tags` khi `requested_remix.is_none()`, nên bản `(Acoustic)`/`(Speed Up)` dùng chung cache với bản `Original` (gây nhiễm âm tính hoặc ghi đè metadata sai suốt 30 ngày).

#### H12. Mất siêu dữ liệu YouTube (Content ID, mô tả, từ khóa) sau khi khởi động lại app hoặc bị bỏ qua đa tab; mất offset/override khi SMTC & YouTube Music nhảy `duration = 0 -> thực` — `ĐÃ CHẠY` (JS) + `CHỈ ĐỌC MÃ` (Rust)
- **Vị trí:** `youtube-extension/content.js:1016-1031`; `youtube-extension/background.js:193-199`; `native/src/state/mod.rs:753-795`; `native/src/smtc.rs:283-289,421`.
- **Nguyên nhân:**
  1. `content.js:1020` gán `sentMetaKey = curMetaSig` trước `sendMessage`, nhưng khi app đang đóng (`resp.ok === false`) hoặc tab bị trọng tài bỏ qua (`{ ok: true, ignored: true }`), `content.js` **không reset `sentMetaKey`**. Khi app mở lại hoặc tab được phát sau đó, Content ID, mô tả, từ khóa và thể loại video không bao giờ được gửi lại.
  2. Với SMTC (Spotify/trình phát) hoặc `ytm:`, khóa lưu `track_time_maps`, `overrides` và `lrc_cache` phụ thuộc `duration_bucket(duration)`. Nếu gói đầu báo `duration = 0.0` rồi ~100ms sau cập nhật `duration = 215.0`, biểu thức `dur_jumped = self.clock.duration > 5.0 && ...` (`state/mod.rs:753`) trả về `false` -> app chỉ cập nhật `clock.duration` mà không nạp lại offset/override theo bucket `d14`, làm người dùng thấy mất offset và mất file `.lrc` sau khi đổi bài hoặc mở lại app.
- **Tái hiện (`ĐÃ CHẠY` phần JS):** `node tests/audit-repro.cjs` (`[REPRO JS-1a]`):
  ```text
  [REPRO JS-1a] after ok:false retry -> musicAttribution= undefined description= undefined
  ```

#### H13. Bộ ba lỗi SMTC: Debounce chống mốc cũ 180ms bị cắt cụt bởi chuỗi `Wake`; `consecutive_skips >= 3` báo dừng giả sau ~70ms; tạm dừng trình phát không có timeline kéo đồng hồ về `0:00` — `ĐÃ CHẠY` (Clock) + `CHỈ ĐỌC MÃ` (SMTC)
- **Vị trí:** `native/src/smtc.rs:331-335,378-395,644-661,708`; `native/src/state/mod.rs:797-800`; `native/src/clock.rs:365`.
- **Nguyên nhân:**
  1. Khi đổi bài có mốc cũ, `smtc.rs:382` dùng `cmd_rx.recv_timeout(180ms)` nhưng mọi sự kiện WinRT `Wake` (đến sau 2–10ms) đánh thức ngay vòng chờ và đọc lại `read_timeline` khi mốc cũ chưa kịp cập nhật; đồng thời xả hết các `Wake` khác (bỏ qua bài nhảy nhanh A -> B -> C).
  2. Khi trình phát ở trạng thái `Changing`/`Opened`, 3 sự kiện WinRT cách nhau > 25ms (~70ms tổng) đủ đẩy `consecutive_skips == 3`, phát `is_stopped = true`, xóa trắng lời và tắt WASAPI.
  3. Trên trình phát không cung cấp `TimelineProperties` (`last_updated_unix_ms == 0`, `position == 0`), khi bấm Pause, điều kiện `if snap.last_updated_unix_ms > 0 || !snap.is_playing` (`state/mod.rs:797`) trở thành `true`, kéo `MediaClock` từ `90.0s` về `0.0s`.
- **Tái hiện (`ĐÃ CHẠY` phần Clock):** `cargo test repro_smtc_timelineless_pause -- --nocapture`:
  ```text
  [REPRO SMTC-8] pos_after_timelineless_pause=0.00s (was 90.00s)
  ```

#### H14. Góp ý thử nghiệm (Tester Feedback) hỏng khi nghe Spotify mà tab Chrome đang ở trang chủ YouTube, và hỏng trên YouTube Music không có `?v=` — `ĐÃ CHẠY`
- **Vị trí:** `youtube-extension/feedback-core.js:14-19,39-72`; `youtube-extension/content.js:583-594,1129-1143`.
- **Nguyên nhân:**
  1. `youtubeIdentity('https://www.youtube.com/')` trả về đối tượng không null (`{ videoId: '', site: 'www.youtube.com' }`), làm `capture()` rẽ vào nhánh YouTube thay vì nhánh SMTC -> loại bỏ sạch trạng thái Spotify (`native: null`).
  2. Trên `music.youtube.com/` hoặc `/playlist?...` (URL không có `?v=`), `getVideoId()` tạo ID giả `ytm:...` -> bị cả `FL_YT_FEEDBACK_SNAPSHOT` lẫn `feedback-core.js` từ chối (`!/^[A-Za-z0-9_-]{11}$/`), dù `verifiedMeta.realVideoId` có thể giữ ID thật.
- **Tái hiện (`ĐÃ CHẠY`):** `node tests/audit-repro.cjs` (`[REPRO JS-2a]`, `[REPRO JS-2b]`):
  ```text
  [REPRO JS-2a] Spotify SMTC while active tab is youtube.com/ -> native= null
  [REPRO JS-2b] YTM playlist (no ?v=) -> browser.videoId=  native= null
  ```

#### H15. Ẩn overlay (`Ctrl+Alt+H`) khi đang tự ẩn Fullscreen gây rò rỉ timer `TIMER_FS_POLL` vĩnh viễn và làm kẹt lệnh hiện lại — `CHỈ ĐỌC MÃ`
- **Vị trí:** `native/src/state/menu_actions.rs:38-49` (`CMD_TOGGLE_VISIBLE`); `native/src/state/remote.rs:373-387` (`patch.visible`); `native/src/state/mod.rs:2012-2014,2102-2110`; `native/src/window.rs:955-956`.
- **Nguyên nhân:** Khi đang ẩn do Fullscreen (`ui.fullscreen_hidden = true`, `TIMER_FS_POLL` 1.5s đang bật), bấm `Ctrl+Alt+H` đặt `self.visible = false` nhưng không tắt `TIMER_FS_POLL` và không xóa `fullscreen_hidden`. Mọi nhịp timer sau đó thoát sớm ở `if !self.visible { return actions; }` nên timer chạy vô hạn dù app đang ẩn; sau khi thoát Fullscreen, bấm `Ctrl+Alt+H` để hiện lại tính `effective_vis = true && !true = false`, làm khung lời không hiện ra cho tới nhịp timer 1.5s kế tiếp.

---

### MỨC TRUNG BÌNH (MEDIUM)

#### M1. Nhiều lỗi kết hợp thao tác trên CC, Override và `DriftWarning` — `ĐÃ CHẠY` (1 phần) + `CHỈ ĐỌC MÃ`
1. **Xóa `.lrc` tùy chỉnh (`CMD_CLEAR_OVERRIDE`) không mở khóa lại YouTube CC (`active_caption_video`) và bỏ qua tiêu đề toàn ký tự đặc biệt (`sig == ""`):** `native/src/state/menu_actions.rs:181-202`, `bridge_http.rs:902-904` (`CHỈ ĐỌC MÃ`). Ngoài ra `CMD_CLEAR_OVERRIDE` không reset `current_time_map`; kéo thả/lưu `.lrc` đặt `has_online_lyrics = false` (khác lúc nạp lại sau restart là `true`), còn `save_warped_override` khi đang hiển thị YouTube CC không đặt lại `source.ext_has_captions = false` (`state/mod.rs:1529-1565`).
2. **Đổi ngôn ngữ phụ đề CC trên video nhạc đang hiện CC dự phòng không cập nhật lời hiển thị:** `native/src/state/events.rs:695-713` kiểm tra `if self.track.bubbles.is_empty()` nên khi đã hiện CC tiếng Anh, đổi sang CC tiếng Việt bị đẩy vào `pending_fallback_cc` mà không thay đổi màn hình (`CHỈ ĐỌC MÃ`).
3. **`DriftWarning` tự ghi đè cảnh báo của chính mình trên bài đã có cache CC v2; không tắt được khi bấm Đặt lại/tắt bật DSP; không an toàn khi Mute:**
   - `state/events.rs:35-42` gọi `reconcile_lyrics_and_cc(false)` -> hit `cc_v2_time_maps` (`state/alignment.rs:194-212`) -> đè nhãn thành `"🎯 Tự căn YT CC (cache v2)"` trong khi `drift_warning` vẫn âm thầm khóa học từ; seek chỉ reset `monitor` ở worker còn UI vẫn chặn (`CHỈ ĐỌC MÃ`).
   - `alignment_monitor.rs:37-41` ghi `0.0` thay vì bỏ qua khung `!is_audible_audio` (mute) và `partition_point` ở dòng 78 mù với đoạn song ca chồng nhau.
   - **Tái hiện (`ĐÃ CHẠY`):** `cargo test repro_alignment_monitor_ -- --nocapture`:
     ```text
     [REPRO DSP-11] fired_during_mute=Some((15.98, -1.6)) blocked=true
     ```
4. **Tìm lại lời (`CMD_REFETCH_LYRICS`) hoặc Sửa tên bài (`override_query_title`) giữ nguyên offset cũ của `AudioDsp`:** `native/src/state/events.rs:284` chỉ reset `current_time_map` nếu nguồn là `YoutubeCc`, không reset `AudioDsp` (`CHỈ ĐỌC MÃ`).
5. **Tắt "Đồng bộ âm thanh DSP" vẫn áp offset `AudioDsp` đã lưu cho các bài khác:** `native/src/config.rs:321-327` (`unverified_map`) chỉ lọc `YoutubeCc`, không lọc `AudioDsp` (`ĐÃ CHẠY` trong `repro_hybrid_cc_escape_hidden_in_menu_and_config_audio_dsp_persists`: `loaded_dsp_offset_when_dsp_off=-4500ms`).

#### M2. Lỗi tương tác Popup & Extension đa tab / Tracklist / Shorts — `ĐÃ CHẠY` (nhiều nhánh) + `CHỈ ĐỌC MÃ`
1. **Nút Phát/Tạm dừng (`#btnAppPlayPause`) nhận sai YouTube khi đã có lời online:** `youtube-extension/popup.js:958-979` kiểm tra `/youtube|list \(/i.test(sourceBadge)`. Khi tải được lời từ LRCLIB/AMLL/NetEase, biểu thức thành `false` và rẽ sang SMTC (có thể bấm nhầm Spotify), còn khi khớp lại gửi sang `activeTab.id` thay vì `feedbackContext.tabId`. **Tái hiện (`ĐÃ CHẠY`):** `[REPRO JS-4a] appPlayingYoutube("LRCLIB")= false appPlayingYoutube("AMLL TTML")= false`.
2. **Trọng tài đa tab lỗi trên nhiều kịch bản:** (a) Hai tab YouTube cùng đang phát (1 tab mute, 1 tab có tiếng) giằng co đổi bài liên tục mỗi 1.8s (`background.js:191`, `events.rs:484`); (b) Tab 1 tạm dừng hoặc gặp quảng cáo đặt `activePlayingAt = 0` nên Tab 2 chiếm quyền ngay lập tức; (c) Chrome throttle tab nền > 3s (`ACTIVE_TAB_HOLD_MS`) khiến tab đang tạm dừng ở tiền cảnh chiếm quyền; (d) `isStopped` từ tab khác xóa trắng Tab 1 khi `activeTabId === null`. **Tái hiện (`ĐÃ CHẠY`):** `[REPRO JS-3a] Tab 2 hijacks paused/ad Tab 1 -> ignored= undefined lastPostedVideo= vidTab2____`.
3. **Danh sách Ứng viên lời (`candidateList`) và Neo câu (`syncLineList`) trong Popup không cập nhật DOM khi đổi bài / lưu `.lrc`:** `popup.js:522-525` (`candKey` thiếu `trackTitle`/`title`/`durationSec`) và `popup.js:381-385` (`trackKey` chỉ gồm `trackTitle|lines.length|filterQ`). **Tái hiện (`ĐÃ CHẠY`):** `[REPRO JS-4c] candKey Song A === Song B -> true`.
4. **Parse Tracklist sai với khoảng giờ ở cuối dòng & ngoặc vuông; bấm chọn chapter trên video không tự bật Tracklist bị khóa kẹt chế độ List:**
   - `"Song Name 00:00 - 03:45"` lấy mốc **kết thúc** `03:45` (`225s`) làm `startSec` và giữ `"00:00"` trong tên bài; `"[00:00] - [03:45] Song Name"` để sót `"[03:45]"` trong tên bài (`content.js:176-205`). **Tái hiện (`ĐÃ CHẠY`):** `[REPRO JS-1c]`.
   - `FL_YT_SELECT_TRACK` (`content.js:1203-1208`) đặt `tracklistInfo.autoEnabled = true` với `manualTrackIdx = null` -> `popup.js:825` ẩn nút `"Tự động"`, không thể thoát chế độ List nếu không tải lại trang (`CHỈ ĐỌC MÃ`).
5. **YouTube Shorts rò rỉ fallback sang `#movie_player` cũ của trang `/watch` trước đó & truy vấn caption toàn cục:** `content.js:665-703,760-764,1084-1096`; `injected.js:273-286` (`CHỈ ĐỌC MÃ`).
6. **Hot-reconnect bỏ qua YouTube Music (`ytm:`) & SPA chuyển video làm bypass disk cache / khóa nhầm CC:** `content.js:1166`, `background.js:135-140`, `injected.js:704-792`, `state/events.rs:536-555,628-653` (`CHỈ ĐỌC MÃ`).

#### M3. Lỗi hiển thị, DPI, Prosody & Renderer — `CHỈ ĐỌC MÃ`
1. **Khởi động lại app trên màn hình HiDPI (150%/200%) âm thầm thu nhỏ khung lời:** `window.rs:1061-1081` lưu `cfg.width`/`cfg.height` theo pixel vật lý đã nhân DPI (tối đa `2400×1600` ở 200%), nhưng `main.rs:140-141` kẹp lại về ngưỡng 96-DPI `240..1200 × 95..800` trước khi tạo cửa sổ! Ngoài ra `WM_DISPLAYCHANGE` (`window.rs:1123-1168`) không lưu lại `width`/`height` sau khi kẹp và không vẽ lại ngay.
2. **Chế độ mặc định `KineticBurst` bỏ qua `smoothed_prosody` (giật bậc 50 Hz trên màn 120–165Hz) và tắt prosody từng từ ở Live DOM CC:** `renderer/mod.rs:747-750,791-801,931-940` tính `self.smoothed_prosody` nhưng chỉ truyền cho `SoftScroll` và `KaraokeLine`, không truyền cho `KineticBurst`. Trong khi `state/mod.rs:2606-2615` cố tình bật WASAPI `ProsodyOnly` cho `is_live_wall_mode` (Live DOM CC), `kinetic.rs:980,1051` lại chặn `if !snap.is_live_wall_mode`.
3. **Chế độ `KaraokeLine` thiếu `D2D1_DRAW_TEXT_OPTIONS_CLIP`:** `renderer/karaoke.rs:282,290,385,395` không cắt dòng chính trong `main_h`, khiến dòng lời dài/xuống dòng (hoặc cỡ chữ 130–150%) vẽ đè trực tiếp lên dòng dịch / câu kế tiếp.
4. **Chế độ `SoftScroll` thu hẹp `max_w` khi `prosody_active` trên cửa sổ rộng (`dip_w > 598`):** `renderer/scroll.rs:151-155,224-239` làm dòng dịch bị lệch trái tới `10.1 DIPs` (vì vẽ từ `x = 14.0` cố định) và làm câu dài nhảy xuống dòng mỗi khi bấm Pause/Play.
5. **Tray Menu `CMD_MODE_KINETIC` thiếu `clear_word_cache()`:** `state/menu_actions.rs:58-62` khác với `CMD_MODE_SCROLL`, `CMD_MODE_KARAOKE` và `remote.rs:416-428`.
6. **`PlainVocalPacer` giật 10 Hz và mất 35% tốc độ trôi ở KineticBurst:** `audio_capture.rs:991-1002` phát `PlainPos` mỗi `100ms` không nội suy; `kinetic.rs:818` kẹp `dt_flow <= 0.065s`, và khi seek không xóa `self.dsp.plain_pos` (`state/events.rs:546`).

#### M4. Lỗi Parser LRC / Enhanced LRC / YRC / KRC / TTML / Xuất `.lrc` / Tokenizer đa ngôn ngữ — `ĐÃ CHẠY`
- **Vị trí:** `native/src/lrc.rs:663-681,703-753,956-971,1076-1147,1415-1435,1510-1528,1637-1755,1777-1804,1844-1863`; `native/src/providers/mod.rs:124-169,590-631`.
- **Các lỗi cụ thể đã tái hiện (`ĐÃ CHẠY`):**
  1. **A2 Enhanced LRC rớt chữ đầu:** `[00:10.00] Alpha <00:10.50>bravo <00:11.00>charlie` chỉ sinh bubble `["bravo", "charlie"]` (mất `"Alpha"`).
  2. **Dòng nhạc cụ `♪` trong YRC/KRC/TTML/CC tạo bubble mồ côi gộp vào câu sau:** Câu `"Alpha bravo"` bị sở hữu 3 bubble `["♪", "Alpha", "bravo"]`.
  3. **Lời Plain dày đặc dồn hàng chục bubble về cùng một `start_time`:** `parse_plain_lyrics_full` không gọi `finalize_synced_lyrics` -> 74 cặp bubble liền kề trùng `start_time`.
  4. **Xuất `.lrc` (`export_warped_lrc`) chèn khoảng trắng vào chữ CJK liền nhau:** `"夜空中最亮的星"` sau xuất & nạp lại thành `"夜空 中最 亮的星"`.
  5. **Thẻ `[offset:+6000]` kẹp sớm về `0.0s` trước bước gộp song ngữ `<0.05s`:** Câu 2 bị gộp thành dòng dịch của Câu 1 và Câu 3 bị xóa mất!
  6. **TTML mất dấu câu giữa các `<span>` và dính liền chữ qua `<br/>`:** `"Alpha, bravo!"` -> `"Alpha bravo"`; `"Alpha<br/>bravo"` -> `"Alphabravo"`. (Ngoài ra `<span>` lồng nhau mất word-level timing, `CHỈ ĐỌC MÃ` `lrc.rs:1689-1755`.)
  7. **Tokenizer `strip_vietnamese_diacritics` chặt vụn từ tiếng Thái có dấu thanh và không tách dấu nguyên âm Hebrew/Ả Rập:** `"ไม่ก้าว"` bị chặt thành `["ไม", "ก", "าว"]`; `"שָׁלוֹם"` != `"שלום"`, `"مُحَمَّدْ"` != `"محمد"`.
  8. **`is_predominantly_cjk` bị đánh lừa bởi header ASCII `[ar:][ti:][by:]`:** Bản dịch tiếng Trung có header ASCII lọt vào bài tiếng Anh/Việt.
- **Output (`ĐÃ CHẠY`):** `cargo test repro_lrc_parser repro_b9 -- --nocapture`:
  ```text
  [REPRO PARSER] a2=["bravo", "charlie"] | yrc_l0=["♪", "Alpha", "bravo"] | plain_dups=74 | cjk_rt='夜空 中最 亮的星' | offset_lines=1 | ttml=('Alpha bravo','Alphabravo') | th=["ไม", "ก", "าว"] he_eq=false ar_eq=false
  [REPRO B9] secondary_picked_is_some=true
  ```

#### M5. Lỗi bắt âm thanh đa trình duyệt / thiết bị không mặc định / Firefox & che log chẩn đoán — `ĐÃ CHẠY` (Logger) + `CHỈ ĐỌC MÃ` (Audio/Config)
1. **Đa trình duyệt & thiết bị âm thanh:** `current_smtc_app_id` không được cập nhật khi `ext_driving == true`, nên mở Chrome trước rồi chuyển sang YouTube ở Edge vẫn bắt nhầm âm thanh Chrome (`audio_capture.rs:253,1257`) và `CMD_SMTC_BLOCK_CURRENT` chặn nhầm app cũ; `resolve_target_process_pid` chỉ dò `GetDefaultAudioEndpoint(eRender, eConsole)` nên trình phát định tuyến ra tai nghe/loa phụ đứng `StandbyNoTarget`; `resolve_browser_root_pid` (`audio_capture.rs:593`) bỏ qua Firefox/Waterfox/Zen (`CHỈ ĐỌC MÃ`).
2. **Che thông tin nhạy cảm trong Logger (`logger.rs:70-159`):** `key=` che nhầm luôn log nội bộ `DSP word cache flushed: key=[REDACTED]`, nhưng lại **bỏ lọt** `accesskey=` (Kugou), `Authorization: Basic ...` và `Bearer  ` (2 dấu cách). **Tái hiện (`ĐÃ CHẠY`):** `cargo test repro_logger -- --nocapture`:
   ```text
   [REPRO LOGGER] dsp='DSP word cache flushed: key=[REDACTED] words=5' | kugou='https://lyrics.kugou.com/download?id=1&accesskey=SUPERSECRET999&fmt=krc' | auth='Authorization: Basic dXNlcjpwYXNz | Bearer  DOUBLE_SPACE_SECRET'
   ```
3. **Config & Cache edge cases (`CHỈ ĐỌC MÃ`):** `cc_v2_time_maps` chưa qua `sanitize_loaded_config` và không backfill `cc_v2_time_map_order` (`config.rs:487-545`), đồng thời khóa dùng `DefaultHasher` không ổn định qua các bản Rust (`state/alignment.rs:7-22`); `apply_catalog_match` không tạo lại `remix_hyps` (`resolver.rs:819-855`); lần chạy đầu tải `amll_index.jsonl` chậm khiến kết quả non-AMLL bị cache 90 ngày dưới bitmask có bật AMLL (`amll.rs:416-425`, `lyrics.rs:1405-1413`); `word_cache_timeline_identity` băm `end_time.to_bits()` câu cuối phụ thuộc `clock.duration`, nên sai lệch 1ms độ dài bài gây miss toàn bộ `dsp_word_cache` (`state/mod.rs:2361-2372`); `is_autostart_enabled()` trả `true` cả khi file `.exe` đã di chuyển khỏi đường dẫn trong Registry (`config.rs:636-649`).
4. **SMTC app ghim bị đóng vẫn rơi sang app khác & đánh thức sau Sleep bị gọi 2 lần:** `smtc.rs:207-220` không trả `Ok(None)` khi app ghim không chạy; `window.rs:1108` gọi `notify_resume()` hai lần liên tiếp khi Windows gửi cả `PBT_APMRESUMEAUTOMATIC` và `PBT_APMRESUMESUSPEND`, trong khi `CaptureCmd::Resume` (`audio_capture.rs:1245-1254`) chỉ reset `prosody` mà không reset `frontend`/`aligner`/`monitor`/`pause_gate` (`CHỈ ĐỌC MÃ`).

---

### MỨC THẤP (LOW)

- **L1. Bỏ qua cơ chế `backoffUntil` khi app đóng nếu tab có cache CC — `ĐÃ CHẠY`:** `youtube-extension/background.js:206-210`, `content.js:1026-1030`. Khi `float-lyric.exe` đã tắt, `content.js` xóa `sentCaptionsForVideo` và đính kèm lại toàn bộ `captions`, khiến `hasCaptions === true` bỏ qua `backoffUntil` và spam `POST /update` mỗi 1.8s. Output: `[REPRO JS-3b] POSTs attempted inside 4s backoff when captions attached= 2`.
- **L2. Kéo thanh trượt tốc độ Remix ghi đĩa `config.json` đồng bộ mỗi 65ms trên UI thread — `CHỈ ĐỌC MÃ`:** `popup.js:1001-1007` -> `remote.rs:369-373` -> `state/mod.rs:1440` (`set_lyric_rate` gọi `persist_current_time_map` -> `save_config` trực tiếp thay vì `ScheduleConfigSave`).
- **L3. Popup nuốt toàn bộ lỗi trả về của `sendAppControl()` — `CHỈ ĐỌC MÃ`:** `popup.js:762-801` trả `{ ok, status, error }` nhưng không caller nào kiểm tra; lỗi `403`/`504` im lặng và `btnCheckUpdate` bị kẹt `"Đang kiểm tra..."` tới nhịp poll sau.
- **L4. Nhấn `Enter` ở ô "Sửa tên bài" chạy tìm kiếm cả khi không phát nhạc; nút "Tự căn CC" vẫn bật trên Spotify — `CHỈ ĐỌC MÃ`:** `popup.js:562,640-642,1058-1071`, `remote.rs:611`.
- **L5. Lỗi hiển thị nhẹ ở Kinetic / Karaoke / Showcase / Tray Menu — `CHỈ ĐỌC MÃ`:**
  - `renderer/mod.rs:784-786`: `kinetic_bottom_reserve` nhảy bậc `28px`/`18px` làm chữ Kinetic giật dọc 1 khung hình khi xuất hiện dòng dịch hoặc khi bấm Pause.
  - `renderer/mod.rs:952` & `scroll.rs:226`: chiều cao dòng dịch `26px`/`28px` cắt chữ khi dòng dịch xuống 2 dòng hoặc cỡ chữ `135–150%`.
  - `renderer/karaoke.rs:178-206`: `find_word_match` bỏ kiểm tra ranh giới từ cho từ non-ASCII ngắn (VD `"ở"` khớp vào giữa `"tưởng"`).
  - `state/mod.rs:1564-1597`: bật Showcase không xóa `ext_driving`/`last_ext_video_id` cũ trong `feedbackContext`; tắt Showcase khi YouTube đang phát gây tra lời 2 lần liên tiếp (SMTC rồi extension).
  - `menu.rs:241,280`: thả `.lrc` khi không phát nhạc hiện mục xóa nhưng bấm không tác dụng; submenu `"Nguồn nhạc SMTC"` có dấu gạch ngang thừa ở cuối khi rỗng.
  - `window.rs:956`: `Instant::now() - Duration::from_secs(5)` có thể panic nếu hệ thống mới khởi động < 5 giây.
- **L6. Lệch nhẹ ở đóng gói phát hành & tài liệu — `ĐÃ CHẠY` + `CHỈ ĐỌC MÃ`:**
  - `scripts/package-release.ps1` chưa đóng gói kèm file `LICENSE` (MIT yêu cầu giữ thông báo bản quyền khi phân phối nhị phân) và chưa bọc xóa `$StageDir` trong `try/finally`.
  - `README.md:3,116` ghi `~2.28 MiB` (thực tế `2.31 MiB`, `ĐÃ CHẠY`); `README.md:111` ghi `182 tests` (thực tế `222` test cũ, `ĐÃ CHẠY`); `README.md:57` ghi nút `"Copy báo lỗi"` trong khi `popup.html:549` là `"Copy chẩn đoán (log)"`; `popup.html:564-568` liệt kê phím tắt nhưng thiếu `Ctrl+Alt+H`.
  - `qqmusic.rs:75-94` thiếu decode một số HTML entity số (`&#45;`, `&#44;`, `&#47;`, `&nbsp;`); `lrclib.rs`/`netease.rs`/`kugou.rs`/`qqmusic.rs` gọi `res.json()` không giới hạn kích thước đọc.

---

## 3. Truy vết toàn bộ chức năng nêu trong `README.md`

| Nhóm chức năng (`README.md`) | Luồng thực thi từ thao tác -> kết quả | Trạng thái & Điều kiện | Nhãn |
|---|---|---|---|
| **Chuyển nóng WARP (tiết kiệm RAM) <-> GPU phần cứng** (`README.md:16`) | Popup `#chkAppLowRam` -> `remote.rs:537` -> `renderer/mod.rs:548` (`set_low_ram_mode` -> `recreate_device`) -> `pacer.set_cap_60fps` | Có chạy trong mã; tự fallback WARP nếu GPU lỗi. Cần mở lại app để Windows giải phóng DLL GPU (đúng như README lưu ý). | `CHỈ ĐỌC MÃ` + `CẦN NGƯỜI THỬ` |
| **VSync `DCompositionWaitForCompositorClock` / `DwmFlush` / ngủ Condvar 0% CPU / trần 6 MB / `Trim()`** (`README.md:17`) | `window.rs:268-431` (`VsyncPacer`), `renderer/mod.rs:59,364,557`, `state/mod.rs:2174-2276` | Đấu nối đầy đủ, có bảo vệ vòng lặp bận khi tắt màn hình/khóa máy. | `CHỈ ĐỌC MÃ` + `CẦN NGƯỜI THỬ` |
| **Phục hồi sau Sleep (`WM_POWERBROADCAST`), đổi màn hình (`WM_DISPLAYCHANGE`), mất GPU, HiDPI, Single-Instance** (`README.md:18`) | `window.rs:1106-1168`, `renderer/mod.rs:278-285,319-337,731-740`, `main.rs:93-115,140-147` | Hoạt động phần lớn, nhưng có lỗi thu nhỏ cửa sổ HiDPI khi restart (**M3.1**), `WM_DISPLAYCHANGE` không lưu `w/h`, và Sleep đánh thức 2 lần + chưa reset hết worker DSP (**M5.4**). | `CHỈ ĐỌC MÃ` + `CẦN NGƯỜI THỬ` |
| **3 chế độ hiển thị (Kinetic 3-Zone, Soft Scroll 3 dòng, Karaoke 2 dòng) + Song ngữ + RTL** (`README.md:20-23`) | `renderer/{mod,kinetic,scroll,karaoke,text_cache}.rs`, `lrc.rs` | Đấu nối đầy đủ (kể cả `HitTestTextRange` & `bidiLevel` RTL). Có lỗi: Karaoke thiếu clip gây đè dòng dịch (**M3.3**), SoftScroll lệch dòng dịch khi `dip_w > 598` (**M3.4**), Kinetic giật dọc khi bật/tắt dòng dịch (**L5**), `CMD_MODE_KINETIC` thiếu xóa cache (**M3.5**). | `ĐÃ CHẠY` (unit test) + `CHỈ ĐỌC MÃ` + `CẦN NGƯỜI THỬ` |
| **Windows SMTC (event-driven, `playbackRate`, ghim/chặn app)** (`README.md:26`) | `smtc.rs` -> `state/events.rs:819` -> `state/mod.rs:740` | Hoạt động cơ bản, nhưng có 3 lỗi race/timeline (**H13**), mất offset khi `duration=0->thực` (**H12**), và app ghim đóng bị rơi sang app khác (**M5.4**). | `ĐÃ CHẠY` (1 phần) + `CHỈ ĐỌC MÃ` + `CẦN NGƯỜI THỬ` |
| **Audio DSP WASAPI Process Loopback (khóa intro ±30s, DJ drop, học từng từ + lan truyền điệp khúc, cache cục bộ)** (`README.md:28`) | `audio_capture.rs`, `dsp_sync.rs`, `state/mod.rs:1091-1275,2592-2656` | **Sai lệch trực tiếp với README:** lan truyền điệp khúc đã bị tắt hẳn trong mã (Mục 4.1). Còn lỗi nghiêm trọng **C2** (PauseGate phá IntroLock MV), **H3** (hỏng offset trên Speed Up), **H2** (slider bị đè), **H8** (chết ở >= 1.7x). | `ĐÃ CHẠY` + `CHỈ ĐỌC MÃ` + `CẦN NGƯỜI THỬ` |
| **Nhịp điệu & nhấn nhá giọng nói (Prosody) trên 3 chế độ & YouTube CC** (`README.md:29`) | `prosody.rs` -> `AtomicU64` -> `renderer/{mod,kinetic,scroll,karaoke}.rs` | Hoạt động trên SoftScroll & Karaoke; **bị thiếu mượt và bỏ qua Live DOM CC** ở KineticBurst (**M3.2**). Đúng là tắt hoàn toàn khi tắt Audio DSP. | `ĐÃ CHẠY` (unit test) + `CHỈ ĐỌC MÃ` + `CẦN NGƯỜI THỬ` |
| **Project 2.5 Auto-Sync YT CC, Hybrid CC, P90, 5 ứng viên lời, kiểm tra lệch (`DriftWarning`), đồng thuận đa nguồn** (`README.md:30-35`) | `state/alignment.rs`, `align.rs`, `alignment_quality.rs`, `alignment_monitor.rs`, `lyrics.rs:724` | Hoạt động cốt lõi, nhưng có nhiều lỗi tương tác quan trọng: **H4** (piecewise thoại hỏng với jitter 0.1s), **H5** (`validate` loại câu `"Oh"` / ad-lib điệp khúc), **H6** (tắt CC sau chỉnh tay lệch trạng thái, không thoát được Hybrid CC từ UI), **M1.3** (`DriftWarning` tự xóa cảnh báo trên cache CC v2). | `ĐÃ CHẠY` + `CHỈ ĐỌC MÃ` |
| **Remix / Speed Up / Slowed / Nightcore (`0.55–1.85x`, `±60s`), Tap-Sync (`Ctrl+Alt+T`), neo câu, lưu `.lrc` theo `video_id`** (`README.md:36-39`) | `clock.rs`, `state/mod.rs:1408-1565`, `lrc.rs:1824`, `lyrics.rs:133-253` | Dùng được cho trường hợp cơ bản; hỏng ở biên `0.55–0.61x` & `1.66–1.85x`, mất điệp khúc lặp khi lưu `.lrc`, sai `lyric_to_media` ~25s, tràn cắt verse (**H7**), và từ chối `Vinahouse` (**H10**). | `ĐÃ CHẠY` + `CHỈ ĐỌC MÃ` |
| **Chrome/Edge Extension 3 tab + bảo mật `127.0.0.1:18973` + bỏ quảng cáo + Shorts + Hot-Attach + Tracklist** (`README.md:40-44`) | `youtube-extension/*`, `native/src/bridge_http.rs` | Đấu nối đủ 3 tab & khớp schema JSON. Nhưng có lỗi: quảng cáo > 5.2s (**H1**), bảo mật pin Origin & `reset_time_map` (**H9**), mất metadata khi app đóng/đa tab (**H12**), Play/Pause & đa tab & Tracklist & Shorts (**M2**), nghi ngờ lỗi 403 trên `/diagnostics` (**Mục 5.1**). | `ĐÃ CHẠY` + `CHỈ ĐỌC MÃ` + `CẦN NGƯỜI THỬ` |
| **Priority 0 kéo thả `.lrc/.ttml/.yrc/.krc/.txt` (2 MB TOCTOU-safe) + Cache ổ đĩa + 5 nguồn lời (AMLL, LRCLIB, NetEase, Kugou, QQ) + YT CC dự phòng** (`README.md:46-56`) | `window.rs:1083`, `state/mod.rs:1726`, `lyrics.rs`, `providers/*` | Đấu nối đầy đủ & đọc TOCTOU-safe đúng thiết kế. Nhưng có lỗi lớn ở AMLL TTML có bản dịch (**C1**), AMLL prefilter không dấu/NFD & `is_pure_noise_segment` (**H10**), cache âm tính sai trên NetEase/Kugou/QQ & `resolve_cache` (**H11**), và xóa override không mở lại CC (**M1.1**). | `ĐÃ CHẠY` + `CHỈ ĐỌC MÃ` |
| **Overlay khóa xuyên chuột, mờ khi rê chuột, ẩn Fullscreen, ẩn OBS/Zoom, Autostart, Showcase, Copy chẩn đoán, Cập nhật GitHub, 5 phím tắt** (`README.md:58-76`) | `main.rs`, `window.rs`, `menu.rs`, `config.rs`, `updater.rs`, `state/menu_actions.rs` | Đấu nối đầy đủ. Lỗi: `Ctrl+Alt+H` khi ẩn Fullscreen (**H15**), Autostart báo dương giả khi dời exe (**M5.3**), che log thiếu `accesskey`/`Basic` (**M5.2**), Showcase rò rỉ `video_id` cũ (**L5**). | `ĐÃ CHẠY` (1 phần) + `CHỈ ĐỌC MÃ` + `CẦN NGƯỜI THỬ` |
| **Góp ý thử nghiệm (Tester Feedback)** (`README.md:91-99`) | `popup.js:1182`, `content.js:1129`, `feedback-core.js`, `feedback.js`, `feedback.html` | Hoạt động khi đang phát `/watch` liên tục (đã pass `tests/feedback.cjs`). Hỏng khi tạm dừng YouTube > 5.2s (**H1**), nghe Spotify lúc đang mở tab YouTube Home, và trên YouTube Music không có `?v=` (**H14**). | `ĐÃ CHẠY` + `CẦN NGƯỜI THỬ` |

---

## 4. Chức năng chưa được tận dụng, mã chết, test rỗng và sai lệch tài liệu

1. **Lan truyền timestamp từ sang điệp khúc lặp lại (mã thừa còn chạy + README quảng cáo sai) — `CHỈ ĐỌC MÃ`:**
   - `README.md:28` vẫn ghi *"tự học timestamp từng từ + lan truyền trực tiếp sang các câu điệp khúc lặp lại"*, nhưng mã đã chủ động tắt hoàn toàn tính năng này (`dsp_sync.rs:1426,1493,2271-2280`).
   - Dù đã tắt, `SyllableWordLearner` vẫn gọi `normalized_chorus_key` (`dsp_sync.rs:1362,1954,2009`), lưu và clone `Option<String>` qua `LearnedLineUpdate.chorus_key` (`1548`), `session_learned_words` (`state/types.rs:179`), `state/mod.rs:2443` chỉ để bị bỏ qua ở `_chorus_key` (`dsp_sync.rs:1426`). Nhánh `!updated_lines.contains(&update.line_idx)` ở `state/mod.rs:2714` là mã chết.
2. **Chức năng thoát Hybrid CC (`reset_track_time_anchors`) đã viết và có unit test nhưng bị UI khóa mất đường bấm — `ĐÃ CHẠY`:**
   - `state/mod.rs:264-284` hỗ trợ quay lại lời online từ Hybrid CC, nhưng `popup.js:452-455` vô hiệu hóa nút Đặt lại/Lưu `.lrc` và `menu.rs:51-53` ẩn lệnh xóa neo khi `anchors == 0 && rate == 1.0 && offset == 0` (chính là trạng thái mặc định của Hybrid CC).
3. **NetEase YRC đã yêu cầu bản dịch/phiên âm từng từ (`ytv=1&yrv=1`) nhưng bỏ phí khi parse — `CHỈ ĐỌC MÃ`:**
   - `native/src/providers/netease.rs:140` gửi tham số `&ytv=1&yrv=1`, nhưng struct `NeLyricResp` (`netease.rs:42-50`) không có trường `ytlrc` / `yromalrc`, toàn bộ dữ liệu trả về bị serde bỏ qua.
4. **Danh sách nhiều bài Content ID (`music_attributions`) truyền từ Extension sang Rust nhưng không dùng để tìm lời — `CHỈ ĐỌC MÃ`:**
   - `bridge_http.rs:78`, `state/events.rs:501,578`, `providers/metadata.rs:74` truyền tối đa 30 `music_attributions`, nhưng `resolver.rs` và các provider không bao giờ đọc mảng này (chỉ kiểm tra `!is_empty()` ở `state/mod.rs:398`).
5. **Chẩn đoán chất lượng căn chỉnh (`AlignmentDiagnostics` & `AlignmentQuality`) tính kỹ nhưng không dùng — `CHỈ ĐỌC MÃ`:**
   - `native/src/alignment_quality.rs:6-22` tính `max_error`, `gap`, `jump`, `reason` và phân biệt `Partial`/`Ambiguous`/`Rejected`, nhưng mã chạy (`align.rs:1437`) chỉ kiểm tra `== Verified` rồi bỏ qua toàn bộ các trường/biến thể còn lại (không ghi log hay hiển thị cho người thử).
6. **`align_plain_to_cc` chỉ là `#[cfg(test)]` — `CHỈ ĐỌC MÃ`:**
   - `native/src/align.rs:1580-1604` chỉ biên dịch trong test dù comment đầu file (`align.rs:9`) giới thiệu như tính năng căn chỉnh lời thuần; thực tế lời thuần đi qua `hybrid_cc` (`state/alignment.rs:138`) nên các câu không khớp CC bị bỏ trống thay vì nội suy.
7. **Unit test cũ bị vô hiệu hóa thành no-op — `CHỈ ĐỌC MÃ`:**
   - `native/src/align.rs:2870-2904` (`test_align_extreme_offset_no_i32_min_overflow`) đặt `base = 2_500_000.0` (`2.5e9 ms`), vượt ngưỡng lọc `86_400_000 ms` của `build_cc_token_stream` (`align.rs:306`), làm `align_synced_to_cc` trả `None` và khối `if let Some(res)` **không bao giờ chạy một assertion nào**.
8. **Giới hạn 140 câu cho danh sách neo tay trong Popup — `CHỈ ĐỌC MÃ`:**
   - `native/src/state/remote.rs:197` cắt `sync_preview_lines` ở 140 câu nên bài dài / liên khúc không thể neo câu từ câu 141 trở đi trong Popup.
9. **Mã chết / biến không đọc rải rác — `CHỈ ĐỌC MÃ`:**
   - `youtube-extension/content.js:890-898`: `hasActiveUserCc` và nhánh `|| !hasActiveUserCc` là mã chết vì `findActiveTrackForTime` (`433-444`) luôn trả `null` nếu `manualTrackIdx === null && !tracklistInfo.autoEnabled`.
   - `youtube-extension/content.js:40,646`: `verifiedMeta.lengthSeconds` gán nhưng không đọc; `verifiedMeta.realVideoId` gán nhưng thiếu khai báo ở literal khởi tạo/reset.
   - `youtube-extension/injected.js:18-19,827`: `window.__flYtMainLoaded` & `__flYtMainVersion = 3` không được đọc.
   - `youtube-extension/feedback.html:16`: `id="listHint"` không được dùng trong JS/CSS.
   - `native/src/align.rs:1557-1559`: nhánh match `HybridCc | TimedCc | CrossProviderMedian` trong `align_synced_to_cc_prepared` không bao giờ tới được; tham số `bias` ở `align.rs:2046` luôn truyền `0.0`.
   - `native/src/state/types.rs:37`: phần tử `Instant` trong `drift_warning: Option<(Instant, f64)>` không bao giờ được đọc.
   - `native/src/dsp_sync.rs:273`: `if (180.0..=3800.0)` bao ngoài một câu lệnh duy nhất `if (300.0..=3400.0)`.
   - `native/src/renderer/kinetic.rs:1333`: kiểm tra `if cfg.fx_enabled` trùng lặp bên trong khối `if cfg.fx_enabled` (`1241`).
   - `native/src/providers/metadata.rs:410,416`: trùng lặp `"où"` trong `FR_WORDS`.

---

## 5. Phần chưa kiểm tra được tự động (`CẦN NGƯỜI THỬ`)

Những hạng mục dưới đây phụ thuộc trực tiếp vào Chrome/Edge thực, Windows DWM/Direct2D/DirectComposition, WASAPI Process Loopback, SMTC của trình phát thật và máy chủ ngoài (YouTube/AMLL/LRCLIB/NetEase/Kugou/QQ/GitHub):

1. **[Ưu tiên cao] Nút "Copy chẩn đoán (log)" (`GET /diagnostics`) trên Chrome/Edge thật:**
   - *Bước thử:* Chạy `float-lyric.exe` -> tải unpacked `youtube-extension/` trên Chrome/Edge -> mở Popup -> chuột phải chọn Inspect mở DevTools (tab Network) -> sang tab `Cài đặt` bấm **Copy chẩn đoán (log)**.
   - *Kiểm tra:* Request `GET http://127.0.0.1:18973/diagnostics` có gửi header `Origin: chrome-extension://...` hay bị thiếu `Origin` và trả về **HTTP 403** (`⚠ Không copy được báo cáo`).
2. **Quảng cáo YouTube > 5.2s & Quảng cáo YouTube Shorts:**
   - *Bước thử:* Phát một MV nhạc trên YouTube đến khi gặp quảng cáo giữa bài dài > 6 giây (hoặc quảng cáo đầu bài > 6 giây), giữ nguyên không bấm Skip trong 8–10 giây; thử thêm cuộn feed YouTube Shorts gặp `ytd-ad-slot-renderer`.
   - *Kiểm tra:* Sau giây thứ 5.2, khung lời có bất ngờ hiện lại / chạy theo đồng hồ quảng cáo hoặc xóa lời bài hát để tìm lời cho tiêu đề quảng cáo hay không (đối chiếu lỗi **H1**).
3. **Tạm dừng YouTube > 6 giây rồi bấm "Ghi nhận góp ý":**
   - *Bước thử:* Đang phát một video YouTube có lời -> bấm Pause -> đợi 7 giây -> mở Popup -> bấm **Ghi nhận góp ý**.
   - *Kiểm tra:* Trang góp ý có báo cảnh báo không ghép được trạng thái app (`native: null`) hay vẫn giữ đầy đủ thông tin nguồn lời / offset / DSP (đối chiếu lỗi **H1**).
4. **Hiệu ứng Direct2D / WARP <-> GPU / VSync / Màn hình HiDPI 150%–200% / Fullscreen / OBS / Sleep-Hibernate:**
   - *Bước thử:* (a) Bật/tắt chế độ Tiết kiệm RAM (WARP <-> GPU) xem Task Manager (RAM & CPU khi pause có về 0%); (b) Trên màn hình 150%/200%, kéo khung rộng > 1300px rồi đóng mở lại app xem có bị thu nhỏ về 1200px không (**M3.1**); (c) Vào game/video Fullscreen chờ overlay tự ẩn rồi bấm `Ctrl+Alt+H`, thoát Fullscreen, bấm `Ctrl+Alt+H` lại (**H15**); (d) Kiểm tra OBS Window/Display Capture xem cờ `exclude_from_capture` có ẩn khung lời không; (e) Cho máy Sleep rồi đánh thức xem SMTC & WASAPI có tự phục hồi không.
5. **WASAPI Process Loopback thực tế & thiết bị âm thanh phụ / đa trình duyệt / chất lượng nghe Adaptive Pacing & Prosody:**
   - *Bước thử:* (a) Chạy nhạc trên Spotify/Chrome có intro MV +15–20s và bật Audio DSP để kiểm chứng lỗi **C2** trên âm thanh thật; (b) Chuyển âm thanh trình phát sang tai nghe USB/loa phụ (không phải Default Console device) xem trạng thái DSP có đứng `StandbyNoTarget` không (**M5.1**); (c) Mở Chrome có nhạc rồi mở YouTube trên Edge xem DSP có bắt nhầm Chrome không; (d) Nghe thử cảm nhận độ mượt Prosody ở Kinetic trên màn 120/144/165Hz (**M3.2**).
6. **YouTube `pot_gated` CC & `music.youtube.com` chuyển bài nhanh:**
   - *Bước thử:* Mở video YouTube nhạc không bật `[CC]` xem `injected.js` lấy `timedtext` ngầm có bị `pot_gated` không; sau đó bật `[CC]` 1 giây xem có phục hồi Auto-Sync không; trên `music.youtube.com` phát từ danh sách phát (không có `?v=`) rồi chuyển bài nhanh xem CC có bị gắn nhầm sang bài mới không và bấm **Ghi nhận góp ý** (**H14**).
7. **Kéo thả file `.lrc`/`.ttml`/`.yrc`/`.krc`/`.txt` thật & Xóa override -> kiểm tra CC & khởi động lại app:**
   - *Bước thử:* Trên video YouTube, mở khóa khung (`Ctrl+Alt+L`), kéo thả một file `.lrc` vào khung -> bấm chuột phải Tray Menu chọn xóa `.lrc` cục bộ -> kiểm tra xem YouTube CC có nhận lại được không mà không cần đổi video (**M1.1**).
8. **Chạy đồng thời Extension trên 2 trình duyệt (Chrome + Edge) hoặc di chuyển thư mục unpacked:**
   - *Bước thử:* Mở `float-lyric.exe`, mở Popup từ Chrome trước rồi mở Popup từ Edge -> thử bấm nút `Tìm lại lời` hoặc `Xóa cache` ở Edge xem có bị từ chối im lặng (`403`) do ghim Origin không (**H9**, **L3**).
9. **Kết nối thật tới các API ngoài (AMLL GitHub Raw/ETag, LRCLIB, NetEase, Kugou, QQ Music, iTunes, Deezer, GitHub Releases):**
   - *Bước thử:* Thử tìm 1 bài tiếng Việt có mặt trên AMLL kèm bản dịch `zh-Hans` (đối chiếu lỗi **C1**), 1 bài tên số (`"2002"` / `"22"` — lỗi **H10**), và bấm **Kiểm tra cập nhật** trong tab `Cài đặt`.

---

*Báo cáo kết thúc tại đây. Chờ người dùng chọn các lỗi/hạng mục ưu tiên cần sửa trước khi thay đổi bất kỳ mã chạy nào.*

## Theo dõi xử lý 2.1 (02/01/2027)

- [Báo cáo Task 2.1](2027-01-02-stabilization-task-2.1.md): H10/H11 và phần M5.3 liên quan metadata/cache đã sửa và kiểm tự động. Các nhận xét audit gốc ở trên được giữ làm baseline; phần máy thật và các mục M5.3 khác vẫn mở.

## Theo dõi xử lý 2.2 (02/01/2027)

- [Báo cáo Task 2.2](2027-01-02-stabilization-task-2.2.md): M4 và B9 đã sửa, 13 fixture độc lập PASS sau sửa, toàn bộ 280 test PASS; giữ dữ liệu audit phía trên làm baseline. H4/H5/H7 và nghiệm thu thực tế vẫn mở.

## Theo dõi xử lý 2.3 (02/01/2027)

- [Báo cáo Task 2.3](2027-01-02-stabilization-task-2.3.md): H7 đã sửa và kiểm tự động, gồm 2 audit đảo assertion và 10 test bổ sung. Mô hình run chung xử lý hai biên rate, loop/cut/hold và từ chối xuất khi không biểu diễn được. H4/H5 (jitter, ad-lib, khoảng nghỉ, validate) vẫn thuộc 2.4; giữ audit gốc làm baseline.

## Theo dõi xử lý 2.4 (02/01/2027)

- [Báo cáo Task 2.4](2027-01-02-stabilization-task-2.4.md): H4/H5 đã sửa và kiểm tự động (3 audit RED → PASS, 3 test mới, Rust 293/293). R3b phục hồi loop dựa trên CC quan sát được, không suy ra từ duration. Giữ ngưỡng validate chung và audit gốc. Nghiệm thu ca thật, CC thiếu/audio-only và Verify Milestone 2 còn mở.

## Theo dõi Verify Milestone 2 (02/01/2027)

- [Báo cáo Verify Milestone 2](2027-01-02-stabilization-milestone2.md): 293/293 regression PASS, build/package PASS; 4 probe mới RED tại metadata version (H10/H11) và timed TTML wrapper (M4). Gate chưa đóng; giữ audit gốc và sửa các phát hiện trước F3.

- 02/01/2027 — [Verify Milestone 2 sau sửa](2027-01-02-stabilization-milestone2.md): R1a/R1b/R2/R3 đều sửa, 4 probe RED → PASS, thêm 5 đối chứng; 302/302 Rust, Clippy, CI extension, release/package PASS. Nghiệm thu thật và F3 còn mở.
