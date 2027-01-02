# Float Lyric · F2 — Tách runtime

02/01/2027 · [Plan stabilization](../plans/2027-01-02-stabilization.md#thứ-tự-commit-cơ-cấu-lại) · [Mục lục](../../README.md) · [Milestone 1](2027-01-02-stabilization-milestone1.md) · [Audit](audit-antigravity.md) · [Thiết kế DSP](../specs/2026-12-29-audio-dsp-sync-design.md) · [Thiết kế P3](../specs/2027-01-01-project3-adaptive-pacing-design.md) · [Quyết định P3](../decisions/2027-01-01-adaptive-pacing-scope.md)

## Mục tiêu, mốc và quyết định

- Nhánh `fix/post-v0.6.0-stabilization`, HEAD `9396c12`. Working tree có các bản vá 1.4 và Milestone 1 chưa commit. Kiểm status và lưu baseline trước khi chạm runtime tại `.superpowers/sdd/2027-01-02-stabilization/f2-baseline/` (ignored). Không đảo hay ghi đè các bản vá đó.
- Tách theo trách nhiệm, không viết lại thuật toán hoặc cắt hàm theo số dòng. Giữ đường dẫn API đang dùng thông qua re-export tại module gốc; dùng `pub(super)` cho quan hệ nội bộ, kể cả test cần kiểm tra trạng thái thật. Giữ cách chia sẻ imports `use super::*` hiện có, tránh tạo nhiều API mới hoặc đổi toàn bộ imports trong cùng lần di chuyển.
- `state`: tách policy/selection/time-map, lệnh timing, DSP và cache, render. Watchdog vẫn thực hiện đúng tại điểm cũ của render tick, nhưng phần quyết định nguồn chuyển vào `source.rs`. Không đổi các module events/remote/menu/worker alignment đã tách trước đó; không thay thứ tự xử lý hay số lần ghi.
- `dsp_sync`: giữ thuật toán thuần độc lập với Windows; phân riêng onset/DP (`word_alignment.rs`) và vòng đời học (`learner.rs`), syllable/chorus key (`syllables.rs`) khỏi cache. Giữ các hằng số, schema serde và I/O.
- `audio_capture`: tách process target, WASAPI/COM, runtime và vòng đời worker. Plan đề xuất `session_clock.rs` riêng; cân nhắc nhưng giữ clock, reset, map và event của một ActiveDspRuntime cùng nhau (401 dòng), tránh phơi thêm state giữa file. Không thêm global loopback, không đổi cơ chế giữ tài nguyên hoặc generation/epoch.

## File runtime trước và sau (dòng vật lý, không tính test submodule)

| Root | Trước F2 | Sau F2 | Module mới (số dòng) |
|---|---:|---:|---|
| `state/mod.rs` | 3.229 | 281 | source 409; cc_policy 429; selection 444; time_map 378; timing 281; word_cache 295; dsp 523; render_tick 299 |
| `dsp_sync/mod.rs` | 2.304 | 57 | frontend 521; template 78; aligner 379; pause_gate 179; plain_pacer 167; cache 164; syllables 49; word_alignment 447; learner 316 |
| `audio_capture/mod.rs` | 1.468 | 159 | target 306; wasapi 290; runtime 401; worker 348 |

21 module mới có phạm vi rõ; không xóa logic để giảm số dòng. Hai file vượt nhẹ mục tiêu 500 dòng (frontend, state/dsp) giữ một trách nhiệm chặt chẽ; không file mới nào vượt 600 dòng. File sẵn có `state/events.rs` (930), `state/remote.rs` (688), `state/alignment.rs` (653) chưa tách thêm; thuộc rà soát tiếp theo, không nới phạm vi F2.

## Kiểm chứng tự động

- Baseline trước refactor: 255/255 Rust, Clippy `--all-targets -- -D warnings` đạt. Sau state: 255/255 và Clippy đạt. Sau toàn bộ ba cụm: 255/255 và Clippy đạt (`--offline --locked`).
- So danh sách test đầy đủ: 254 tên đầy đủ không đổi; `state::prosody_badge_keeps_existing_sync_source` chuyển đến `state::dsp::prosody_badge_keeps_existing_sync_source`; 255 tên hàm vẫn còn. Không thêm/bỏ/skip test.
- Kiểm theo thứ tự dòng code từ snapshot và từng module bằng script `verify-move.cjs`, loại scaffolding import/module/impl, visibility, dòng trắng, banner và dấu đóng wrapper, xử lý riêng lời gọi watchdog tại vị trí cũ. Đạt ở cả 3 root/21 module. Đây là đối chiếu chuyển mã, không phải chứng minh tương đương hành vi toàn diện. Đường ghi, event, track_gen, seek_epoch và reset giữ nguyên câu lệnh theo đối chiếu này.
- Trong lúc tách DSP/WASAPI có lỗi truy cập private khi check; sửa visibility giới hạn nội bộ tại các điểm dùng, không sửa thân hàm để làm xanh test.
- `git diff --check` đạt (Git cảnh báo LF/CRLF, không phải lỗi whitespace). Toàn block CI extension (JS/DOM/manifest và 5 CJS) đạt; các ca audit reproduction chưa sửa thuộc Đợt 2–3 vẫn xác nhận như baseline. `cargo build --release --offline --locked` đạt. Package script `-SkipBuild` chạy trong thư mục cô lập; ZIP 15 entry, toàn bộ 13 file extension và EXE khớp SHA256 với nguồn/binary build.

## Nghiệm thu thủ công và giới hạn

Chưa chạy UI, âm thanh, SMTC, Chrome/Edge thật; không đóng các mục thủ công trong Milestone 1 hoặc P3. Không thay root EXE/dist và không phát hành. Không lưu dữ liệu âm thanh/lyric/log người dùng trong docs. Chưa tạo commit F2; lần trước Git bị từ chối ghi `.git/index.lock`. Tiếp theo: commit tách riêng khi có quyền, kiểm máy thật và tiếp tục 2.1/F3 theo plan.

- [Task 2.1 — Metadata, phiên bản và cache](2027-01-02-stabilization-task-2.1.md), thực hiện sau F2 trên cùng working tree.
