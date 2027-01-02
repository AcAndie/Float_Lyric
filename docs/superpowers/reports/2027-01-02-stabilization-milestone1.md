# Float Lyric · Milestone 1 — Kiểm chứng và review nhánh

02/01/2027 · [Plan stabilization](../plans/2027-01-02-stabilization.md) · [Mục lục](../../README.md) · [Audit gốc](audit-antigravity.md) · [Thiết kế P3](../specs/2027-01-01-project3-adaptive-pacing-design.md) · [Quyết định P3](../decisions/2027-01-01-adaptive-pacing-scope.md) · [Điều tra ca nghe](../investigations/2027-01-01-field-test-six-cases.md)

## Phạm vi và mốc Git

- Nhánh `fix/post-v0.6.0-stabilization`; đối chiếu `5b02a10` (`main`, `v0.6.0`) và snapshot `fde1b2a`.
- Các commit trước khi tiếp tục: `3caafc4` (0.1), `e1b2655` (0.2), `b165e7b` (0.3/F1), `a28ed40` (1.1), `06c0170` (1.2), `9396c12` (1.3). Lượt này tiếp nhận 10 file Task 1.4 đang sửa, chưa commit; kiểm diff trước khi tiếp tục. Không coi bản release v0.6.0 hiện có là bản đã sửa.
- Review theo diff từng commit runtime, đối chiếu test và đường liên module; tập trung lỗi còn sót thuộc Đợt 0–1. Không thay thế kiểm toán bảo mật toàn diện hay nghiệm thu âm thanh thực tế.
- Sau kiểm chứng cuối, `git add` bị chặn: không tạo được `.git/index.lock` (Permission denied, exit 128). Không stage/commit được; HEAD vẫn `9396c12`. Các thay đổi 1.4 và review đã lưu trong working tree, cần commit từ môi trường có quyền ghi Git trước khi tiếp tục.

## Quyết định khi hoàn thiện 1.4

| Vấn đề | Phương án cân nhắc, lựa chọn và cách kiểm |
|---|---|
| H1/M2: pause/ad làm watchdog mất phiên | Không nâng watchdog vô hạn vì tab chết sẽ giữ phiên. Dùng keepalive nhẹ (nhịp quan sát ~3,6s ở heartbeat 1,8s), tách lastSeen khỏi playing, lưu owner qua worker restart, loại tab khác pause/mute và xử lý stop. Native không để heartbeat pause/ad giành lại nguồn SMTC đang phát khác. Kiểm mô phỏng 30,6s, khoảng cách dưới 5,2s và đóng tab owner. |
| H12: xác nhận metadata/caption | HTTP 200/echo ID chỉ chứng minh nhận gói, không chứng minh app dùng bài đó. Chọn roundtrip bounded 2s qua `WakeSender` + oneshot hiện có, UI trả accepted/ignored, `needMeta` độc lập với CC. Không xếp xác nhận từ app cũ thiếu ID là bằng chứng. Kiểm phản hồi bị từ chối, thiếu ID, sai ID, retry, chapter CC và app trở lại sau backoff. |
| H12: duration chưa biết | Nạp lại override và map theo duration khi đủ thông tin, không ghi đè chỉnh tay đang có, vô hiệu phiên DSP/alignment cũ nếu phục hồi map. Kiểm điều kiện biên và dữ liệu cấu hình/override giả trong thư mục tạm. |
| H13: Wake dồn / pause thiếu timeline | Dùng cửa sổ debounce đủ thời gian, đếm transient kèm wall clock; poll nhanh trong transient, đọc lại properties nếu Wake dồn. Không sync về 0 khi thiếu timeline. Kiểm timer/flags và đồng hồ bằng test không phụ thuộc SMTC thật. |
| H14: feedback Home + Spotify / YTM thiếu v | Home thường không phải trang video; với YTM chỉ nhận snapshot player có ID thật hoặc synthetic ID. Ghép native bằng ID, tab và vị trí phù hợp, không tạo link từ synthetic ID. Kiểm fixture giả, không đưa nội dung người dùng vào docs. |
| L1: CC bypass backoff | Bỏ ngoại lệ, giữ backoff 4s cả khi captions có dữ liệu. Kiểm số lần POST khi bridge tắt và hồi phục. |

## Phát hiện khi review

| Ưu tiên | Kết luận | Xử lý |
|---|---|---|
| Cao | **ACK giả, mất metadata:** `bridge_http.rs` trước phần hoàn thiện 1.4 echo video ID sau send, không biết sự kiện bị bỏ do showcase/owner/SMTC; background cũng fallback sang ID request. | Sửa trong 1.4: reply từ `state/events.rs`, bỏ fallback ID, test thiếu/sai ACK, không gắn xác nhận khi native ignored. |
| Cao | **Heartbeat pause giành lại nguồn:** `drain_smtc_events` có thể nhường Spotify nhưng `drain_extension_packets` tiếp theo vẫn nhận heartbeat cũ; SMTC quảng cáo có thể ghi đè bài gốc. | Sửa trong 1.4 tại native và test tranh nguồn; cần kiểm ứng dụng thật. |
| Cao | **H9 còn hở từ 0.2:** `requires_extension_origin_for_control` bỏ `select_candidate_idx`, `toggle_showcase`, `visible`, còn test nhầm tên `resync_cc` (route thực là `resync_with_cc`). Các đường này có thể flush DSP cache/persist CC TimeMap. | Bổ sung vào policy và sửa test theo luồng thực. Test mới RED trước sửa tại `audit_repro::test_bridge_origin_policy_guards_writes_and_ignores_reads`. Giữ `toggle_play` trực tiếp và GET chỉ đọc tương thích. Đổi hành vi đối với client local không có Origin dùng các thao tác cache này; Chrome/Edge cần nghiệm thu. |
| Trung bình | Các test audit còn lại có assertion **tái hiện hành vi lỗi**, không phải test chứng minh đã sửa. `repro_*`: chuẩn hóa tên/Unicode, remix, alignment filler/jitter, slope, loop/cut export và parser; JS-1c, JS-4a, JS-4c vẫn phát hiện lỗi. | Không đảo kỳ vọng cho xanh giả. Theo dõi ở 2.1–2.4 và 3.2. |
| Trung bình | F1 đã tách 6 khối test, nhưng runtime vẫn có file lớn. Chưa phải toàn bộ refactor theo trách nhiệm. | F2/F3/F4/F5 theo plan, không mở rộng lượt này. |
| Cần nghiệm thu | Mô phỏng không đủ chứng minh UI/WinRT, browser timer throttling, vòng đời tab thực, độ trễ request và âm thanh thật; origin pin/CORS không phải authentication chống tiến trình local. | Thử thực tế trước phát hành, không cam kết chất lượng timing hoặc an toàn ngoài phạm vi test. |

## Kiểm chứng tự động

**Đạt trên mã cuối sau bổ sung policy H9:**

| Kiểm chứng | Kết quả |
|---|---|
| `cargo test --offline --locked --manifest-path native/Cargo.toml` | 255 đạt, 0 lỗi, 0 ignored, 0 lọc |
| `cargo clippy --offline --locked --manifest-path native/Cargo.toml --all-targets -- -D warnings` | 0 cảnh báo/lỗi |
| Chạy nguyên block verify extension trong `.github/workflows/release.yml` | 6 JS, 5 CJS kiểm cú pháp; manifest, DOM IDs, URL allowlist, forbidden tokens đạt; cả 5 CJS đạt |
| `cargo build --release --offline --locked --manifest-path native/Cargo.toml` | Thành công; bản build `native/target/release/float-lyric.exe` |
| `scripts/package-release.ps1 -SkipBuild` trên bản sao riêng | ZIP 1,28 MB, đủ 15 entry, so SHA256 byte của 13/13 file extension và EXE khớp nguồn build; kiểm checksum ZIP khớp `SHA256SUMS.txt` |
| `git diff --check` | Đạt, chỉ cảnh báo chuẩn hóa line endings (LF → CRLF) |

So `post-0.3-tests.txt` với `post-1.4-tests.txt`: 243 → 255; 8 test tái hiện được đổi tên thành regression tương ứng (C1, C2, H3, H8 ×2, H13, Hybrid escape, AlignmentMonitor), thêm 12 test ròng; không lấy số lượng thay cho đối chiếu tên. F1 trước đó đã đối chiếu chính xác 243 tên hàm.

Gói kiểm thử cục bộ (không phải release): `.superpowers/sdd/2027-01-02-stabilization/package-check-5290a42c26344da0b5345b0e96ed4e56/dist/FloatLyric-v0.6.0-win64.zip` (đường dẫn bị Git ignore). EXE SHA256 `ca41a6acddae9c3e6c95b83afd538f6a4b8de97f10bcab67ed374a87264ced7c`; ZIP SHA256 `18a07ba4f0c5e2b1bf701f18a5c05997e3a04d97e5b0da0e291ee8da0de2d42b`. Không ghi đè `dist/` hoặc `float-lyric.exe` ở root dự án. Version vẫn 0.6.0; không upload, tag, merge hay push.

## Nghiệm thu thủ công (chưa thực hiện)

- [ ] Chrome và Edge thật: reload cả extension và app cùng mốc, pause/ad 4/6/30s, đóng tab, tab mute, worker restart, nhiều tab; không phá trình phát khác. Đối chiếu phản hồi native với player.
- [ ] Windows SMTC thật: Spotify + YouTube Home, pause thiếu timeline, Wake dồn/chuyển bài nhanh, duration từ 0, browser mất kết nối. Không đánh giá mất phiên chỉ bằng test helper.
- [ ] YTM thiếu ID, chapter, feedback tab/bài/mốc khớp và cố ý không khớp, origin pin 403 và control hợp lệ trên từng browser.
- [ ] Nghe lại theo [phiếu P3](2027-01-01-project3-verification.md). Không ghi lời bài, audio, hoặc raw log người dùng vào repo.

Kết luận phạm vi: Đợt 0–1 đã triển khai, kiểm chứng tự động tách khỏi xác nhận thủ công; chưa đóng P3, chưa phát hành bản vá và chưa triển khai Đợt 2. Sau nghiệm thu mốc này, thực hiện F2 hoặc 2.1 theo ưu tiên plan.

## Tiếp theo

- [F2 — Tách runtime không đổi hành vi](2027-01-02-stabilization-f2.md), thực hiện trên snapshot working tree này; xem báo cáo riêng để phân biệt với các sửa lỗi 1.4/review.
