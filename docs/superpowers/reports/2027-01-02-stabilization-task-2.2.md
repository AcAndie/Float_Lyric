# Task 2.2 — Parser, xuất Enhanced LRC và tokenizer đa ngôn ngữ

Ngày thực hiện: 02/01/2027. Mốc Git đã biết trước và sau triển khai: `9396c12`, nhánh `fix/post-v0.6.0-stabilization`. Working tree đã có thay đổi 1.4, F2 và 2.1 chưa commit; không hoàn tác hoặc ghi đè các thay đổi đó.

Liên kết: [plan 2.2/M4](../plans/2027-01-02-stabilization.md), [audit gốc M4 và B9](audit-antigravity.md), [Task 2.1 — Unicode/cache](2027-01-02-stabilization-task-2.1.md), [mục lục](../../README.md).

## Mục tiêu và quyết định

- Giữ chữ hiển thị và thứ tự, không tạo bubble cho dòng phi lời, không làm rơi dòng do offset. Round-trip cùng parser với map đồng nhất phải giữ câu, secondary, token và thời gian trong ±5,01 ms (làm tròn centisecond) cho mẫu có thể biểu diễn.
- Không viết lại parser hoặc bộ đồng bộ. Phần duyệt TTML lồng nhau, xử lý dấu câu, br và phân loại primary đã được sửa ở 1.1; tiếp tục dùng chung và bổ sung fixture. Tách phân bổ ước lượng từ timing có sẵn để không áp sàn 45/60 ms lên mọi timestamp Enhanced LRC.
- Xem xét giữ quy tắc xuất chèn khoảng trắng, hoặc sửa riêng CJK. Chọn xuất theo chuỗi display gốc, tìm lần lượt vị trí token, giữ dấu câu và whitespace thật. Nếu token và display không đối chiếu được, ưu tiên giữ cả câu và timing cấp dòng thay vì tạo chữ không có trong nguồn. Thêm tag kết thúc và tag liên tiếp thể hiện khoảng nghỉ; không ép các dòng đã clamped cách 60 ms. Hai dòng có tag từ độc lập là hai primary, còn ghép bilingual <50 ms trên timestamp gốc vẫn được giữ với dòng secondary không có tag.
- Xem xét nới sàn thời lượng plain sau khi dồn vào cuối; chọn dành ngân sách thời gian trước rồi chia phần dư theo trọng số hiện có. Nếu số từ quá lớn, hạ sàn phù hợp dung lượng, không tăng thời gian media để chứa thêm từ.
- Dùng normalization lookup mới của 2.1 cho alignment, giữ dấu kết hợp Thái trong token, bỏ niqqud/harakat khi so khớp; không đổi display hoặc chữ ký persistence legacy. Dùng helper bỏ markup trước khi tính tỷ lệ CJK đối với secondary LRC. Không đổi schema cache/config/override.

## Triển khai

| Phần | Kết quả |
| --- | --- |
| LRC/Enhanced LRC | Giữ phần trước tag đầu; đọc dấu kết thúc, timing ngắn, gap; ghép bilingual trước áp offset; lọc marker trước ghép. |
| YRC/KRC/YouTube CC | Kiểm tra dòng có lời trước khi tạo bubble, không gắn marker mồ côi sang dòng sau; bảo toàn chỉ số raw-row của secondary KRC. |
| TTML | Giữ sửa 1.1; test span lồng, br/dấu câu, marker, khoảng nghỉ và round-trip. |
| Plain | Chia thời gian theo ngân sách; 300 và 600 từ trong 20s không trùng start hoặc vượt cuối. |
| Xuất Enhanced LRC | Bảo toàn CJK liền chữ, dấu câu, secondary, onset/end và gap trên dữ liệu biểu diễn được; hỗ trợ dòng một từ. |
| Tokenizer | Thai không vỡ bởi dấu, Hebrew/Arabic có dấu và không dấu so khớp; header LRC không lấn tỷ lệ CJK. |

Bộ fixture theo định dạng tại `native/src/lrc/fixtures/`: Enhanced LRC, YRC, KRC, TTML, YouTube CC, plain/script. Thay test audit M4 gom nhiều assertion kỳ vọng lỗi bằng regression độc lập; đảo B9 sang kỳ vọng đúng, giữ test TTML 1.1. Test pacing E2E kiểm tra timing sau đọc lại thay vì whitespace cụ thể do serializer sinh ra trước đây.

## Kiểm chứng tự động

- Trước sửa: Rust 268/268 PASS. Snapshot các file liên quan trong thư mục bỏ qua Git `.superpowers/sdd/2027-01-02-stabilization/task-2.2-baseline/`.
- RED: 10/10 fixture đầu tái hiện mất từ, ghép sai, orphan, timing/gap, CJK, plain dense, script; ca marker trùng timestamp bổ sung cũng RED riêng. Sau sửa: 13/13 fixture PASS; toàn bộ 280/280 Rust PASS (thêm 13, thay 1 composite bằng fixture); Clippy all-targets -D warnings PASS.
- CI extension: kiểm tra JS, manifest, DOM binding và 5 CJS PASS. Release build offline locked PASS; đóng gói độc lập PASS, ZIP 15 entry, đủ 13 file extension và EXE khớp SHA256.
- Git diff --check PASS sau triển khai và cập nhật tài liệu (cảnh báo LF/CRLF thông thường).

## Giới hạn, khác biệt và bước tiếp

- Enhanced LRC cũ dựa trên việc tag tự sinh khoảng trắng; giờ giữ whitespace thật của nguồn, kể cả CJK. Nguồn malformed, timestamp xung đột hoặc mật độ dưới độ phân giải 10 ms không thể bảo toàn từng timing riêng biệt một cách tuyệt đối. Dữ liệu có token không trùng display có fallback cấp dòng; dòng plain chỉ là timing ước lượng. Quy tắc bilingual khi hai dòng plain gần nhau có thể mơ hồ.
- Việc bỏ nudge 60 ms làm giảm sai lệch post-cut trong fixture; tuy nhiên audit H4/H5 vẫn cho thấy inverse của loop sai, thiếu lần lặp và không loại dòng bị cắt. Không coi đó là hoàn thành 2.3; không thay đổi thuật toán time-map.
- Chưa chạy app/overlay, Chrome/Edge, SMTC, nghe thực tế với các định dạng hoặc kiểm nguồn provider trực tiếp. Không phát hành bản mới, không thay exe ở root hoặc ZIP dist sản phẩm; Git không có quyền ghi, commit vẫn mở.
- Tiếp theo: Task 2.3 (H7 trước H4/H5); F3 tách parser runtime riêng theo plan; nghiệm thu Milestone 2 sau các mục còn lại.

Tiếp nối: [Task 2.3 — LyricTimeMap, loop/cut và xuất LRC](2027-01-02-stabilization-task-2.3.md). H7 đã được xử lý ở đây, H4/H5 còn thuộc Task 2.4.

**Theo dõi Verify Milestone 2:** [Báo cáo review](2027-01-02-stabilization-milestone2.md). M2-R3 còn RED ở timed TTML wrapper có timed children.

**Kết quả sau sửa review:** [Verify Milestone 2](2027-01-02-stabilization-milestone2.md) đạt gate tự động. M2-R3 đã sửa, timed child được giữ timing riêng cùng secondary; CC revision r3. Nghiệm thu thật và commit còn mở.
