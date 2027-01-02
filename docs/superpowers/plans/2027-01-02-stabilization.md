# Float Lyric sau v0.6.0 · Sửa lỗi và chia nhỏ mã nguồn

[Mục lục](../../README.md) · [Báo cáo gốc và các mã lỗi](../reports/audit-antigravity.md) · [Plan P3](2027-01-01-project3-adaptive-pacing.md) · [Sáu ca nghe](../investigations/2027-01-01-field-test-six-cases.md) · [Quyết định P3](../decisions/2027-01-01-adaptive-pacing-scope.md) · [Thiết kế P3](../specs/2027-01-01-project3-adaptive-pacing-design.md) · [Phiếu kiểm chứng P3](../reports/2027-01-01-project3-verification.md)

Ngày 02/01/2027. Mốc đối chiếu `main` tại `5b02a10` cùng năm file audit chưa commit. Phạm vi hiện tại là kiểm tra và lập kế hoạch. Các tên module bên dưới là đề xuất. Chưa chọn số phiên bản mới.

## Kết luận kiểm tra lại

| Bằng chứng | Kết luận và giới hạn |
|---|---|
| C1 · `providers/amll.rs:466` → `providers/metadata.rs` | Đầu vào chấm điểm là toàn bộ TTML. Mẫu song ngữ bị loại ngay lúc chấm. Cần tách phần chữ chính để nhận diện ngôn ngữ, giữ XML gốc cho renderer. Chưa xác định tần suất trên kho thật. |
| C2, H3 · `audio_capture.rs:790,1005–1040,1083` | Mỗi frame chạy aligner trước, nhưng gate vẫn có thể nhận frame trước khi có khóa tin cậy. Test cho thấy drop sớm. Ở 1,25× sau 20 s, phần tăng do rate là 5 s và bị tính thành drop. Chưa chứng minh offset sai tồn tại sau khởi động lại. |
| H2 · `state/remote.rs:331` và `state/mod.rs:1367` | Chỉnh tương đối đi qua adjust_offset, đặt tuyệt đối ghi map riêng và thiếu bước reset tại nhánh này. Cần test xuyên từ lệnh đến frame và event cũ trước khi kết luận UI luôn bị ghi đè. |
| H1, H12, H14 · `content.js`, `background.js`, `feedback-core.js` | Mô phỏng xác nhận thiếu gói quảng cáo, mất metadata khi thử lại và thiếu thông tin native. Watchdog Rust là 5.200 ms. Chưa chạy chuỗi trình duyệt → native → SMTC thật. |
| H4–H8, H10, H13, M1, M4, M5 | Có test một số nhánh. Ví dụ đồng hồ khi pause không có timeline đã tái hiện, còn thứ tự Wake và debounce SMTC cần test riêng. Không suy rộng kết quả cho cả nhóm. |
| Mục 4.7 báo cáo | Test extreme offset có gọi aligner và kiểm panic. Nhánh None đi qua mà không kiểm kết quả. Cần xác định kết quả hợp lệ và kiểm trực tiếp phép toán biên. Không xếp cả test là mã chết. |

### Kiểm chứng tự động tại mốc trên

- [x] Trong native chạy `cargo test --offline --locked -- --skip repro_bridge`. 241 đạt, 0 lỗi, 1 lọc ra. Gồm 222 test cũ và 19 test tái hiện. Không chạy lại ca H9 về phân quyền. Mục H9 bên dưới chỉ là yêu cầu phòng vệ.
- [x] `cargo clippy --offline --locked --all-targets -- -D warnings` đạt. Node 24.15.0 kiểm cú pháp 6 JS và 4 CJS, chạy feedback, playback-clock, tracklist-cc và audit-repro đạt. 11 tình huống JS trong audit xác nhận hành vi lỗi.
- [x] Đọc workflow release. CI đang gọi đích danh ba script cũ, sáu file JS và trích hàm từ popup.js. Các file mới có thể lọt kiểm tra dù được copy vào ZIP.
- [ ] Chưa build, đóng gói, chạy ứng dụng, gọi dịch vụ thật, thử thiết bị hay đo tài nguyên trong lượt này. Tách kết quả này khỏi báo cáo build trước.

## Thứ tự sửa và tiêu chí đóng

Mỗi ô là một đầu việc, có thể chia thành nhiều commit. Giữ mã C/H/M/L của báo cáo để truy ngược. Với ca chỉ đọc mã, viết test chứng minh trước. Nếu không tái hiện thì ghi điều kiện và giữ mở hoặc bác bỏ bằng bằng chứng. Khi sửa, chuyển đúng từng assertion từ mô tả lỗi sang xác nhận kết quả mong muốn. Tách các test chứa nhiều lỗi độc lập trước khi đảo kỳ vọng. Không bỏ qua cả nhóm để làm xanh CI.

### Đợt 0 · Giữ mốc và bảo vệ dữ liệu

- [x] 0.1 Tách các thay đổi audit khỏi bản sửa. Lưu danh sách test theo hành vi, thêm kiểm tra JS còn thiếu vào CI, sửa test biên số nguyên. Chạy với cấu hình, cache và override tạm. Không đọc ghi dữ liệu thật cho test.
- [x] 0.2 H9, M5.2, L3. Áp dụng cùng chính sách phân quyền cho mọi thay đổi có tác dụng ghi/xóa, giữ thao tác đọc không làm đổi trạng thái cấp quyền. Che thông tin riêng trước khi ghi log hoặc sao chép. Dùng dữ liệu giả để kiểm output, xác minh thao tác hợp lệ trên Chrome và Edge, hiển thị rõ khi bị từ chối. Chưa kết luận nguyên nhân lỗi chẩn đoán trên máy thật.
- [x] 0.3 Tách khối test lớn theo bảng dưới trong commit chỉ di chuyển. Có thể hoãn từng file nếu đang sửa gấp. Kiểm danh sách test cũ và mới theo tên hàm, không chỉ đếm tổng.

### Đợt 1 · Lấy đúng lời và giữ đúng đồng hồ

- [x] 1.1 C1 + phần TTML của M4. Dùng chung quy tắc nhận diện phần chính của parser và scorer. Test cùng một bản đơn ngữ, thêm bản dịch, phiên âm và bản sai ngôn ngữ. Ba ca đầu giữ nguồn chính và timing, ca sai vẫn bị loại. Kiểm đường đi từ ứng viên đến parse.
- [x] 1.2 C2, H3, H8. Chỉ cho phép tạo drop khi có căn cứ đã đồng bộ. Tách tốc độ phát, lyric rate, offset nền và drop tạm. Kiểm intro 0/18/30 s, drop thật sau lock, seek lùi nhỏ, 1×/1,7×/2× và lyric rate 0,8/1/1,25. Không sinh drop giả, không mất drop thật, không tích lũy sai số khi replay. Kiểm lại file cấu hình tạm sau restart.
- [x] 1.3 H2, H6, M1, L2. Slider, hotkey, tray, reset và tắt CC/DSP cùng đi qua một đường đổi map. Ghi cache cũ đúng timeline trước khi đổi, vô hiệu event cũ, cập nhật nhãn từ map mới, gộp ghi cấu hình khi kéo. Giữ chỉnh tay. Test Hybrid không anchor, cache CC v2, xóa override, refetch, đổi tên, tắt/bật và mở lại. Không cộng offset hai lần. DriftWarning bỏ frame mute, xét dòng chồng, không tự mất do cache.
- [ ] 1.4 H1, H12–H14, M2, L1. Tách việc duy trì phiên khỏi trạng thái đang phát. Chỉ xác nhận metadata khi app nhận đúng bài. Thử pause/quảng cáo 4/6/30 s, đóng tab thật, đa tab mute, restart, duration 0 → có giá trị, Home + Spotify, YTM thiếu ID, Wake dồn và pause thiếu timeline. Không nhảy về 0, không giữ phiên chết, không trộn hai bài vào feedback. Backoff vẫn có hiệu lực khi có CC.

**Mốc kiểm tra đầu tiên** — 0 và 1 đạt trên mẫu tổng hợp, sau đó thử Chrome/Edge và Windows thật. Nếu cần phát hành bản vá sớm, giữ lại thay đổi độc lập đã đạt và nêu rõ phần còn mở. Chưa dùng điểm nhịp từ để đánh giá các ca sai bài hoặc lệch câu.

### Đợt 2 · Phiên bản bài, cấu trúc câu và xuất file

- [ ] 2.1 H10, H11, M5.3. Chuẩn hóa Unicode thống nhất khi lập chỉ mục, lọc và chấm điểm. Giữ tiêu đề số, một chữ, tên Việt, DJ và named remix. Phân biệt lỗi tạm với không tìm thấy, tách key Original/Acoustic/remix. Test timeout → thành công, đổi phiên bản và cache cũ. Chỉ tăng phiên bản cache bị đổi nghĩa, bảo toàn override.
- [ ] 2.2 M4. Tách bộ mẫu theo định dạng. Kiểm ký tự đầu Enhanced LRC, dòng nhạc cụ, plain dày, offset âm/dương, ngắt dòng và span lồng TTML, YRC/KRC, CJK, Thái, Hebrew và Ả Rập. Parse → xuất → đọc lại phải giữ chữ, thứ tự và thời gian trong độ phân giải định dạng.
- [ ] 2.3 H7 trước H4/H5. Xác định miền rate toàn cục và độ dốc cục bộ riêng. Kiểm hai biên 0,55–1,85×. Với loop, ánh xạ ngược cần biết lượt lặp. Với đoạn cắt, định nghĩa rõ câu bị bỏ. Khi xuất phải duyệt theo thứ tự phát, đủ số lần lặp, không đặt câu vào đoạn bị cắt. Nếu chưa biểu diễn được thì báo rõ và giữ file cũ.
- [ ] 2.4 H4, H5, R3b. Kiểm jitter ±100 ms quanh thoại, khoảng nghỉ >20 s, câu đệm và điệp khúc có biến thể. So với ca âm sai phiên bản, thiếu đoạn, loop dài. Mốc không lùi trong cùng phân đoạn. Không nới toàn bộ ngưỡng validate để cứu một mẫu.

### Đợt 3 · Giao diện, thiết bị và P3

- [ ] 3.1 H15, M3, M5.1/3/4, L5. Kiểm vòng đời timer fullscreen, DPI 100/150/200%, chuyển màn hình, sleep/resume, app ghim đóng, autostart sau di chuyển, thiết bị phụ và nhiều trình duyệt. Một lần resume chỉ khởi động lại worker cần thiết. Ba chế độ không đè bản dịch, không giữ cache sai, kiểm Prosody khi live và màn hình tần số cao.
- [ ] 3.2 M2 còn lại, L3–L4, mục 4.8. Dùng định danh nguồn và bài cho play/pause, danh sách ứng viên và neo. Kiểm chuyển SPA/Shorts, chapter thủ công, timestamp cuối dòng/ngoặc, trên 140 câu, Enter khi rảnh, trạng thái nút và lỗi lệnh. Đối chiếu popup và tray.
- [ ] 3.3 L6, mục 4.1–4.9. Sửa README về lan truyền điệp khúc, đường plain/Hybrid, số test và kích thước theo build. Giữ lan truyền tắt theo P3. Chỉ bỏ tính toán dư sau khi kiểm tương thích cache. Kiểm nơi đọc trước khi bỏ cờ, trường, nhánh hoặc tham số. Đưa bản dịch NetEase, danh sách attribution và diagnostics chưa dùng vào danh sách cân nhắc riêng, chưa mở rộng tính năng.
- [ ] 3.4 R4 và P5. Nghe lại sáu ca đã ghi, tách sai nguồn, sai câu, sai từ. Đo cold/replay, DSP tắt/bật, ba chế độ, ít nhất 10 mốc độc lập mỗi bài đủ điều kiện. Ghi trung vị và P90 sai số tuyệt đối, CPU/RAM khi chạy và pause theo phiếu P3. Chỉ thử thêm thuật toán nếu còn lỗi có thể đo.

## Thiết kế và quyết định tổ chức mã

Viết lại đồng loạt làm khó phân biệt lỗi cũ với sai khác do di chuyển. Chỉ cắt theo số dòng lại dễ tạo nhiều file phải sửa cùng lúc. Chọn di chuyển theo trách nhiệm sau khi đã có test mô tả hành vi. Giữ đường import hiện tại bằng re-export có phạm vi hẹp, giữ AppState sở hữu trạng thái, không tạo thêm bản sao timeline, framework hoặc crate.

Ưu tiên 200–500 dòng cho file mới. Từ 600 dòng xem lại ranh giới, trên 800 dòng ghi lý do hoặc tạo việc tách tiếp. Đây là ngưỡng rà soát, áp dụng cả test. Hàm dài trên 80 dòng cần xem có đang vừa quyết định vừa thực hiện I/O hay không. Không tạo file chỉ để bọc một lời gọi.

### Bản đồ di chuyển

Số dòng vật lý đo ngày 02/01, tính cả test chưa commit. Cột test tính từ thuộc tính cfg(test) của khối tests cuối file đến EOF, không tính helper rải rác. Dấu — nghĩa là chưa tách số đo. Tên Rust tương đối với native/src, tên JS tương đối với youtube-extension.

| File hiện tại | Tổng | Khối test | Đích đề xuất và trách nhiệm |
|---|---:|---:|---|
| state/mod.rs | 4.217 | 1.412 | Giữ khai báo, khởi tạo. state/source.rs chọn nguồn và watchdog, cc_policy.rs xét CC, timing.rs nhận chỉnh tay và lưu map, dsp.rs điều phối worker, word_cache.rs quản lý học và phục hồi, selection.rs nhận lời, render_tick.rs điều phối frame. Giữ alignment.rs, events.rs, remote.rs, menu_actions.rs và types.rs theo vai trò sẵn có. |
| dsp_sync.rs | 4.173 | 1.892 | dsp_sync/mod.rs xuất API, frontend.rs tạo frame, template.rs dựng mask, aligner.rs tìm lock, pause_gate.rs giữ/thả, plain_pacer.rs điều tốc plain, learner.rs học từ, cache.rs định dạng cache. |
| align.rs | 2.948 | 644 | align/index.rs lập chỉ mục CC, tokens.rs chuẩn hóa và ghép từ, piecewise.rs tìm đoạn, repeat.rs nhận diện lặp, hybrid.rs ghép câu, consensus.rs đồng thuận. Dùng lại alignment_quality.rs và alignment_monitor.rs. |
| lrc.rs | 2.527 | 581 | lrc/types.rs kiểu chung, parse_lrc.rs, ttml.rs, yrc.rs, krc.rs theo định dạng thực tế, plain.rs nội suy, finalize.rs chuẩn hóa, export.rs xuất file. Nếu KRC dùng chung parser thì giữ chung. |
| lyrics.rs | 2.475 | 887 | lyrics/lookup.rs điều phối truy vấn, overrides.rs lời cục bộ, cache.rs đọc ghi, ranking.rs xếp ứng viên. Giữ giao tiếp từng dịch vụ trong providers. |
| audio_capture.rs | 2.178 | 735 | audio_capture/target.rs chọn tiến trình, wasapi.rs quản lý tài nguyên Windows, worker.rs vòng đời, runtime.rs xử lý frame và event, session_clock.rs đổi mốc thời gian. Giữ thuật toán thuần trong dsp_sync. |
| renderer/kinetic.rs, renderer/mod.rs, window.rs | 1.958 / 1.181 / 1.233 | — | Tách bố cục, chuyển động, vẽ Kinetic. Tách tài nguyên thiết bị khỏi điều phối renderer. Window tách DPI, hiển thị và timer. Giữ vòng đời COM và luồng UI. |
| providers/metadata.rs, providers/mod.rs | 1.503 / 1.396 | — | Tách language.rs, version.rs, query.rs, scoring.rs. Dùng một quy tắc chuẩn hóa cho tìm và chấm, không đổi chuỗi hiển thị. |
| bridge_http.rs | 1.293 | — | Tách kiểu gói tin, định tuyến, chính sách quyền và tạo phản hồi. Giữ schema tương thích với extension hiện hành. |
| popup.js | 1.335 | — | Giữ khởi tạo và nối sự kiện. Tách app-client.js gọi native, popup-state.js tính trạng thái, popup-sync.js điều khiển timing, popup-candidates.js dựng danh sách. Dùng lại feedback-core.js. |
| content.js | 1.285 | — | Giữ vòng đời trang. Tách playback.js nhận phiên và đồng hồ, tracklist.js phân tích chapter, captions.js quản lý CC, heartbeat.js gửi và thử lại. background.js vẫn chọn tab. |

### Thứ tự commit cơ cấu lại

- [x] F1 cùng 0.3. Đưa test nội bộ vào module con tests/ theo chủ đề, dùng super và phạm vi riêng tư hiện có. Hai khối lớn nhất giải phóng 3.304 dòng khỏi file chính nhưng vẫn còn 2.805 và 2.281 dòng. Không tính di chuyển là xóa mã. Đưa các ca audit về đúng module sau khi sửa, giữ ca xuyên module riêng.
- [ ] F2 sau 1.2–1.3. Tách state theo thứ tự helper thuần → cache → timing → DSP → frame. Remote và menu chỉ dịch lệnh. Tiếp tục tách dsp_sync rồi audio_capture. Mỗi lần kiểm thứ tự event, track_gen, seek_epoch, reset và số lần ghi.
- [ ] F3 sau từng phần đợt 2. Tách parser → provider → lookup → align. So cùng fixture trước/sau về thứ tự ứng viên, số dòng, bubble, nguồn timing, map, file xuất và cache. Không đổi schema trong commit di chuyển.
- [ ] F4 sau 1.4 và 3.2. Chuyển kiểm tra cú pháp CI sang duyệt file, kiểm DOM trên mọi script popup, thay kiểm tra phụ thuộc vị trí hàm bằng test hành vi. Cập nhật thứ tự script trong manifest, popup.html, hot-attach và môi trường VM của test. Giữ tách biệt script trang và content script, không mở rộng permissions. Thử cài mới, reload và gắn vào tab đang mở.
- [ ] F5 sau 3.1. Tách window và renderer cuối cùng khi đã có mốc so sánh trên máy thật. Rà tiếp resolver.rs, config.rs, state/events.rs, injected.js và smtc.rs nếu còn nhiều trách nhiệm. Kiểm ZIP có đủ module và EXE trùng bản release.

### Quy tắc nghiệm thu và quay lui

- Mỗi commit chỉ sửa một hành vi hoặc di chuyển một nhóm. So diff, chạy test liên quan rồi toàn bộ Rust, Clippy, JS và kiểm DOM. Trước bàn giao chạy release và package. Nếu đổi tên module làm mất test, đối chiếu danh sách và khôi phục trước khi đi tiếp.
- Nếu phát sinh sai khác, hoàn tác riêng commit di chuyển hoặc bản sửa liên quan. Không xóa cache thật, không ghi đè file người dùng để thử. Đổi định dạng dữ liệu phải có test đọc bản cũ và đường quay lui.
- [ ] Thủ công A — Chrome và Edge, chẩn đoán, quảng cáo, pause, đa tab, YTM, chuyển bài và feedback. Đối chiếu mục 5.1–3, 5.6 và 5.8 của báo cáo.
- [ ] Thủ công B — Windows, DPI, fullscreen, OBS, GPU/WARP, sleep, âm thanh, kéo thả và xóa override. Đối chiếu mục 5.4–5, 5.7.
- [ ] Thủ công C — dịch vụ ngoài và cập nhật, mục 5.9. Chỉ dùng nguồn nội dung được phép. Ghi môi trường, mốc, kết quả tổng hợp và sai khác. Không đưa lời, âm thanh hoặc log thô vào repo.

## Nhật ký

- [x] 02/01/2027 · Kiểm tra lại. Đọc báo cáo và đối chiếu các đường xử lý trọng yếu ở 5b02a10 cùng thay đổi audit. Kết quả tự động ở đầu plan. Sai khác so với báo cáo gốc là lọc một test, phân biệt phạm vi test extreme offset và chưa xác nhận lưu sai qua restart.
- [x] 02/01/2027 · Lập bản đồ file, phân nhóm C1–C2, H1–H15, M1–M5 và L1–L6, gắn với P3. Chỉ sửa tài liệu. Tiếp theo làm 0.1, sau đó 0.2 và 1.1. P3 vẫn mở.
- [x] 02/01/2027 · Hoàn thành 0.1 trên nhánh `fix/post-v0.6.0-stabilization` (tách snapshot audit tại `fde1b2a`). Cô lập `config::app_data_dir()` trong `#[cfg(test)]` + helper `with_temp_app_data_dir` (không đọc/ghi `%APPDATA%\FloatLyric`), lưu danh sách test baseline, cập nhật `.github/workflows/release.yml` duyệt động toàn bộ `youtube-extension/*.js` và `tests/*.cjs`, bổ sung kiểm tra mốc 50.000s + biên `i32::MIN`/`i32::MAX` vào `test_align_extreme_offset_no_i32_min_overflow`. Tự động: `cargo test --offline --locked` (243/243 đạt), `cargo clippy --all-targets -- -D warnings` (0 cảnh báo), 6 JS + 4 CJS đạt. Thủ công: chưa chạy. Tiếp theo: 0.2 (H9, M5.2, L3).
- [x] 02/01/2027 · Hoàn thành 0.2 (H9, M5.2, L3) sau mốc `3caafc4`: (1) `bridge_http.rs` bỏ `ExtensionOriginPin::observe` trên route đọc/404, thay bằng `allows_cors` thuần đọc không đổi pin, áp Origin pin thống nhất cho mọi `/control` ghi/xóa (`offset_ms`, `reset_time_map`, `tap_sync_first`, `open_release`, cấu hình/nguồn lời...) trong khi giữ thao tác chỉ đọc/bộ nhớ (`visible`, `toggle_play`, `toggle_showcase`, `resync_cc`, `select_candidate_idx`) không đổi pin; (2) `logger.rs` giữ nguyên `key=` nội bộ DSP nhưng che `?key=`/`&key=`, `accesskey=`, `Basic `, `Bearer  ` (nhiều khoảng trắng) và trường JSON nhạy cảm; (3) `popup.html`/`popup.js` thêm `#controlErrorBanner`, hiển thị rõ lỗi 403/504/mạng cho `/control` và `/diagnostics`, khôi phục trạng thái `btnCheckUpdate` khi bị từ chối. Tự động: `cargo test --offline --locked` (243/243 đạt), clippy 0 cảnh báo, 6 JS + 5 CJS (thêm `tests/popup-control.cjs`) đạt. Thủ công: cần kiểm Chrome/Edge ở Thủ công A. Tiếp theo: 0.3 (F1).
- [x] 02/01/2027 · Hoàn thành 0.3 + F1 (commit chỉ di chuyển, sau mốc `e1b2655`): tách toàn bộ khối `#[cfg(test)] mod tests` của 6 file lớn (`state/mod.rs`, `dsp_sync.rs` → `dsp_sync/`, `audio_capture.rs` → `audio_capture/`, `align.rs` → `align/`, `lrc.rs` → `lrc/`, `lyrics.rs` → `lyrics/`) vào 15 file test con theo chủ đề (mọi file đều dưới 600 dòng: 138–593 dòng), giữ nguyên toàn bộ import công khai và phạm vi riêng tư. Đối chiếu từng tên hàm test trước/sau (`baseline-tests-0.1.txt` vs `post-0.3-tests.txt`): khớp 243/243 (0 test mất). Tự động: `cargo test --offline --locked` (243/243 đạt), clippy 0 cảnh báo. Tiếp theo: Đợt 1 · 1.1 (C1 + phần TTML của M4).
- [x] 02/01/2027 · Hoàn thành 1.1 (C1 + phần TTML của M4) sau mốc `b165e7b`: tách `lrc::extract_ttml_primary_lines` dùng chung giữa `parse_ttml_full`, `metadata::strip_lyric_markup` và `metadata::count_meaningful_lyric_lines` (bỏ `x-translation`/`x-roman`/`x-bg` và header XML nhiều dòng khi chấm điểm nhưng giữ nguyên XML gốc cho renderer); sửa `parse_ttml_full` giữ dấu câu giữa các `<span>`, tách khoảng trắng qua `<br/>`, duyệt đệ quy `<span>` bọc lồng nhau để giữ word timing, và không tạo bubble mồ côi cho dòng `♪`. Tự động: `cargo test --offline --locked` (244/244 đạt, gồm 4 biến thể C1 + TTML M4), clippy 0 cảnh báo. Tiếp theo: 1.2 (C2, H3, H8).
- [x] 02/01/2027 · Hoàn thành 1.2 (C2, H3, H8) sau mốc `a28ed40`: (1) `audio_capture/mod.rs` chỉ cho `VocalPauseGate` chạy sau khi `LiveDspAligner::is_aligned()`, sửa `compute_drop_shift_at` và `apply_drop_anchor_release` trừ theo `media_t * lyric_rate` (tách riêng tốc độ phát, `lyric_rate`, offset nền và drop tạm), kẹp `new_base_offset_sec` trong `±60s`, reset `pause_gate` khi khóa lệch >0.15s, và sửa `sync_clock` chỉ chặn nhiễu <=120ms thay vì chốt lệch trước tới 0.75s; (2) `dsp_sync/mod.rs` bổ sung `LiveDspAligner::with_lyric_rate`, tích lũy `step_sec` thực tế và chuyển ngưỡng `evaluate_mid_refinement` sang độ dài media >= 12s để hoạt động ở 1x/1.7x/2x; (3) `state/events.rs` & `state/mod.rs` gửi `sync_clock` ngay khi đổi `playback_rate`. Tự động: `cargo test --offline --locked` (244/244 đạt, gồm intro 0/18/30s, drop thật sau lock, lưu/nạp `native_config.json` tạm + replay, `lyric_rate` 0.8/1.0/1.25, `playback_rate` 1x/1.7x/2x, seek lùi nhỏ -0.6s), clippy 0 cảnh báo. Tiếp theo: 1.3 (H2, H6, M1, L2).
- [x] 02/01/2027 · Hoàn thành 1.3 (H2, H6, M1, L2) sau mốc `06c0170`: (1) hợp nhất mọi đường đổi `LyricTimeMap` (slider offset/rate, phím tắt, Tray Menu, neo câu, đặt lại, tắt CC/DSP) qua `apply_time_map_mutation_core` / `apply_time_map_edit`: vô hiệu alignment cũ, ghi/xóa cache từ trên timeline cũ trước khi đổi, giữ chỉnh tay khi tắt CC/DSP, xóa `drift_warning` & nhãn cũ, reset DSP session (kèm `session_time_map` cả khi `DspRunDecision::Stop`/đổi phiên), không lưu offset giờ video của Hybrid CC vào `track_time_maps`, gộp ghi `config.json` qua `ScheduleConfigSave` khi kéo thanh trượt (`silent`); (2) mở khóa nút Đặt lại & Lưu `.lrc` trên Popup (`isHybridCc`) và Tray Menu (`should_show_clear_anchors`), phục hồi bản studio trước khi áp cache CC v2 trên Hybrid, bỏ qua cache CC v2 khi có `drift_warning`, xóa `cc_v2_time_maps` trong `clear_all_caches`; (3) sửa `AlignmentMonitor` bỏ qua frame mute không nối đệm đứt đoạn và hỗ trợ dòng song ca chồng nhau bằng prefix-max; sửa `CMD_CLEAR_OVERRIDE` mở khóa `active_caption_video` + hỗ trợ `sig` rỗng, `save_warped_override` xóa `ext_has_captions`, `CMD_REFETCH_LYRICS`/sửa tên bài xóa offset tự động `AudioDsp`/`YoutubeCc`, đổi ngôn ngữ CC dự phòng áp dụng ngay, `config::unverified_map` bỏ qua map `AudioDsp` khi tắt DSP. Tự động: `cargo test --offline --locked` (250/250 đạt), clippy 0 cảnh báo, 6 JS + 5 CJS đạt. Thủ công: chưa chạy. Tiếp theo: 1.4 (H1, H12–H14, M2, L1).
- Khi hoàn thành từng ô, cập nhật ngay tại đây ngày, mốc Git đã biết, thay đổi, test tự động, thử thủ công, sai khác và việc tiếp theo.
