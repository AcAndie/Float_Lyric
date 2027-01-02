# Task 2.3 — LyricTimeMap, loop/cut và xuất Enhanced LRC

Ngày thực hiện: 02/01/2027. Nhánh `fix/post-v0.6.0-stabilization`, mốc Git đã biết `9396c12`. Working tree đã chứa 1.4/F2/2.1/2.2 chưa commit. Không hoàn tác các thay đổi trước.

Liên kết: [plan 2.3/H7](../plans/2027-01-02-stabilization.md), [audit H7 và H4/H5](audit-antigravity.md), [điều tra remix](../investigations/2027-01-01-remix-sync-drift.md), [Task 2.2](2027-01-02-stabilization-task-2.2.md), [mục lục](../../README.md).

## Lý do, mục tiêu và lựa chọn

- Audit H7 chỉ ra ngưỡng nội suy cũ 0,62–1,65 khác với phạm vi rate toàn cục 0,55–1,85; chiều ngược tìm theo khoảng lyric hoặc neo lớn nhất, không mô tả đúng jump và lần lặp. Export duyệt một lần theo thứ tự nguồn, bỏ lần lặp và giữ dòng trong đoạn cắt.
- Cân nhắc chỉ nới ngưỡng và sửa inverse bằng tìm neo gần nhất. Cách đó vẫn không xử lý đầy đủ nhiều lần xuất hiện của cùng câu, khoảng nghỉ và boundary. Chọn dùng một quy tắc hình học đoạn chung cho chiều tiến và chiều ngược; tách logic vào `clock/warp.rs`, không đổi cấu trúc JSON/time-map keys.
- Rate toàn cục vẫn được sanitize/round theo chính sách hiện hành, local slope được tính chính xác từ hai neo. Hai miền độc lập hiện cùng dải 0,55–1,85; dung sai số thực nhỏ ở biên, không làm tròn local slope. Ngoài dải: slope thấp không âm => phát tự nhiên rồi hold; slope quá lớn hoặc âm => phát tự nhiên rồi jump tại neo kế tiếp. Giữ quy tắc trước neo đầu và sau neo cuối. Điểm nhảy được neo quyết định, không tự suy ra vị trí cắt từ audio.
- Tách affine vocal spans thành run liên tục theo cả thời gian media và lời. Khoảng hold không tạo lần phát lời; interval half-open, onset ở neo kế tiếp thuộc run mới, endpoint đúng cuối run được biểu diễn. Inverse mặc định lấy lần phát sớm nhất thực sự tồn tại, trả None nếu bị cắt; khi có evidence media, lấy lần phát gần evidence nhất. Align/quality dùng inverse có ngữ cảnh nhưng **không nới ngưỡng H4/H5, không triển khai 2.4**.
- Export duyệt tất cả lần xuất hiện, sắp theo media, cùng một run cho từng câu và từ; giữ secondary và cách ghép display của 2.2. Bỏ câu không được phát, không đẩy timestamp giả; khi biết duration, không xuất onset ngoài duration. Nếu chỉ envelope ước lượng dài hơn đoạn phát nhưng đủ word timing, cắt envelope ở biên. Nếu jump nằm trong từ/câu hoặc chỉ phần sau câu được phát, từ chối xuất toàn bộ thay vì ghi một bản sai.
- Hai neo kề cùng mốc lyric với provenance AudioDsp dùng quy ước hold rõ của session drop. Với neo tay/legacy thiếu provenance, không thể phân biệt lặp hay nghỉ nên giữ hành vi tiến cũ nhưng từ chối lưu, yêu cầu thêm neo. Không tạo schema mới. Giữ quy tắc clamp pre-roll về 0 của Task 2.2 để tương thích UI/override cũ.

## Thay đổi và kiểm thử

| Vùng | Thay đổi |
| --- | --- |
| Clock | `clock/warp.rs`: cùng classifier cho forward và inverse, run half-open, inverse Option và nearest occurrence. Forward render không cấp phát. |
| LRC | `export_warped_lrc` trả Result, nhận duration tùy chọn, loop/cut/hold theo thứ tự phát, giữ khoảng nghỉ, nội dung và secondary từ 2.2. |
| Save override | `lyrics::save_warped_override_for` xuất hoàn chỉnh trước ghi file, truyền lỗi về UI; AppState chỉ reset timeline/cache sau lưu thành công. |
| Align/quality | Tính sai số reverse theo occurrence phù hợp media evidence, không tạo match cho lyric timestamp bị cắt. Giữ policy validate cấu trúc (2.4). |
| Tests | `clock/warp_tests.rs`, `lrc/fixtures/warp_export.rs`, persistence fixture với thư mục tạm. Chuyển hai audit H7 từ assertion ghi nhận lỗi sang hồi quy đúng. |

Tự động:
- Snapshot sau 2.2 và baseline 280/280 PASS; đảo assertion hai audit H7 -> 2 RED trước sửa (loại mismatch rate và inverse/loop/cut).
- Sau sửa: H7 2/2 PASS; thêm 10 test độc lập (4 clock, 5 export, 1 lưu override). 290/290 Rust PASS, Clippy all-targets `-D warnings` PASS. Kiểm 0,55/0,58/1,75/1,85 với rate toàn cục khác local; offset, nhiều occurrence, cut không inverse, hold/resume, tempo liên tục giữa câu, secondary và word offsets của lần lặp, duration, malformed map, boundary và không còn dòng bị cắt. Test file tạm xác nhận byte giữ nguyên ở hai ca xuất thất bại, thay thế đúng ở ca thành công.
- Trường hợp audit cũ inverse lyric 55 trả 79,94s nay trả 55s; cut giữ dòng sau neo ở 50s và bỏ 15 dòng không phát trong fixture. Loop giữ cả ba dòng lần phát bổ sung thay vì mất hoàn toàn.
- Git diff --check PASS. CI extension (JS/DOM/manifest và 5 CJS) PASS, release build offline locked PASS; ZIP cô lập PASS, 15 entry, đủ 13 file extension và EXE khớp SHA256.

## Giới hạn và tiếp theo

- Không có dữ liệu định danh cấu trúc đoạn thì không thể tự xác định chính xác vị trí loop/cut/hold; giải pháp biểu diễn theo neo hiện có, không suy đoán từ nội dung. Slope thật ngoài local range (ví dụ ca remix cũ có đoạn >1,85) vẫn được coi jump và validator có thể từ chối; jitter, ad-lib, hole >20s và exact repeated blocks thuộc Task 2.4.
- Neo tay hai mốc thời gian khác nhau có cùng lyric mà không có neo xen giữa là mơ hồ; cần người dùng thêm neo. Luật re-tap gần nhau và dữ liệu legacy không thay đổi. Không khôi phục tự động những file override cũ đã lưu thiếu lời; cần lấy bản gốc và lưu lại nếu muốn.
- Không tăng phiên bản hoặc schema/key persistence. Map đã lưu sẽ dùng hình học mới; dữ liệu cấu hình cũ vẫn đọc được.
- Chưa nghiệm thu nghe thực tế trên overlay/Windows/Chrome/Edge/SMTC; test persistence dùng thư mục tạm, chưa chạm override người dùng. Không stage/commit/push do quyền Git chỉ đọc; không phát hành, không thay root EXE hoặc ZIP dist sản phẩm.
- Tiếp theo: [Task 2.4 H4/H5/R3b](2027-01-02-stabilization-task-2.4.md) đã triển khai sau báo cáo này; Verify Milestone 2 và F3 vẫn là các bước riêng theo plan.

**Theo dõi Verify Milestone 2:** [Báo cáo review](2027-01-02-stabilization-milestone2.md). Các test đã cam kết vẫn PASS, gate chung còn mở vì 2.1/2.2.

**Kết quả sau sửa review:** [Verify Milestone 2](2027-01-02-stabilization-milestone2.md) đạt gate tự động. Các regression vẫn PASS trong suite 302/302 sau sửa 2.1/2.2; không thay đổi thuật toán riêng của task. Nghiệm thu thật và commit còn mở.
