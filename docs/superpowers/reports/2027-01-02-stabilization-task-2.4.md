# Task 2.4 — CC alignment: jitter, khoảng nghỉ và loop dài

Ngày thực hiện: 02/01/2027. Nhánh `fix/post-v0.6.0-stabilization`, mốc Git đã biết `9396c12`. Tiếp tục trên working tree chứa 1.4/F2/2.1–2.3 chưa commit; không hoàn tác thay đổi trước.

Liên kết: [plan 2.4/H4/H5/R3b](../plans/2027-01-02-stabilization.md), [audit](audit-antigravity.md), [Task 2.3](2027-01-02-stabilization-task-2.3.md), [plan P2.5/R3b](../plans/2027-01-01-project2.5-adaptive-alignment.md), [điều tra sáu ca](../investigations/2027-01-01-field-test-six-cases.md), [mục lục](../../README.md).

## Nguyên nhân, mục tiêu và quyết định

- H4: mốc run được đặt theo onset CC nhiễu nhưng lyric lại lấy theo median offset. Sau đoạn thoại dài, onset của câu đầu có thể rơi vào hold/jump và không có ánh xạ ngược đúng. Chọn đặt anchor tại thời điểm media suy từ timestamp lyric thật và offset của run; biên cut dùng cùng công thức, kiểm bằng inverse thực thi từ 2.3. Không nới toàn bộ tolerance để bỏ qua lỗi hình học.
- H5: validator kiểm khoảng trống dựa trên index thô trong khi matcher chỉ lấy dòng có khả năng phân biệt. Câu đệm đơn, dòng credit và meta có thể bị nhầm thành đoạn hát thiếu bằng chứng. Chọn dùng rank trong đúng tập distinctive (cùng giới hạn 18 token) cho coverage/hole. Dòng hiển thị không bị xóa; thiếu dòng distinctive vẫn bị tính.
- H5: đếm cụm ba câu giống hệt nhau không nhận ra điệp khúc thứ hai của nguồn có một ad-lib ở đầu/cuối. Không dùng fuzzy match tự do vì có thể gộp lời của phiên bản khác. Chọn khóa đếm cụm chỉ bỏ một từ đệm giọng hát thuộc whitelist ở mỗi mép và giữ tối thiểu ba token; so số occurrence không chồng lấn với nguồn. Không dùng khóa nới này để gán lời/bản dịch hoặc thay nội dung hiển thị.
- R3b: bản lặp dài có thể vượt số candidate được giữ trong DP, hoặc lặp đoạn điệp khúc giống nhau nhiều lần bên trong một chu kỳ. Không dùng tổng thời lượng, phép modulo, dự đoán audio-only hoặc thay playbackRate. Đo phase/period giữa các lần xuất hiện CC không chồng lấn bằng ít nhất ba onset khớp chính xác thuộc một cụm duy nhất trong nguồn. Chỉ mở rộng qua những cue thực sự tồn tại ở cả hai occurrence, có nội dung chính xác và thống nhất phase/period trong 0,65s (kiểm tra cục bộ); không suy diễn cue thiếu. Khi không thống nhất, chỉ giữ cụm chính xác được xác nhận, bỏ đề xuất xung đột. Hybrid dùng timeline media và giữ fallback cho khu vực thiếu bằng chứng. Không ghi đè span đã xác nhận từ DP.
- Không đổi ngưỡng global median/P90/coverage, schema clock hoặc cache người dùng. Bump khóa cache tự động CC `cc2|r1` → `cc2|r2` để không tái sử dụng kết luận cũ. Tách logic repeat theo trách nhiệm vào `align/repeats.rs`; tra span DP bằng binary search trên các khoảng đã sắp xếp thay vì quét toàn bộ cho từng cue.

## Kiểm chứng tự động

- Baseline 290/290 Rust; snapshot các file liên quan trong thư mục `.superpowers/sdd/2027-01-02-stabilization/task-2.4-baseline/` (Git ignore). Đảo ba audit H4/H5 thành assertion hành vi đúng: 3 RED. Fixture loop dài mới RED do mất bản dịch occurrence của điệp khúc bên trong chu kỳ.
- H4: ±100 ms và 0 ms quanh biên thoại dài; YtCcPiecewise, inverse và export onset sai số tối đa yêu cầu 110 ms, 8/8 dòng, không lùi khi lấy mẫu media 100 ms.
- H5: khoảng nghỉ hơn 20s có câu đệm nhưng không thiếu dòng distinctive, điệp khúc có biến thể ad-lib đều Verified. Ca âm thiếu dòng distinctive và ca âm sai phiên bản vẫn không được xác minh; cụm thứ ba sau hai điệp khúc hợp lệ bị từ chối ngay cả khi thêm ad-lib, từ có nghĩa không bị coi là ad-lib.
- R3b: fixture 8 chu kỳ, 23 dòng mỗi chu kỳ, hai khối điệp khúc nội bộ giống nhau, period 100s khác duration nguồn 96s, phase 7s; Hybrid khôi phục đủ 184/184 cue nguồn, đúng onset và secondary theo occurrence, intro và cue ngoài pha đơn lẻ giữ fallback. Map identity; xây lại sau restart mô phỏng cho cùng kết quả; xuất và parse lại đủ cue, đúng text/secondary và timestamp trong 11 ms.
- Sau sửa: Rust 293/293 PASS, Clippy all-targets `-D warnings` PASS (3 test mới; ba audit được chuyển sang hồi quy dương, cache test cập nhật revision). Toàn block CI extension JS/DOM/manifest và 5 CJS PASS; release build offline locked PASS. ZIP cô lập có 15 entry: 13 file extension và EXE khớp SHA256, 1 hướng dẫn cài đặt không rỗng. Kiểm tra ZIP ban đầu bỏ sót file hướng dẫn trong script xác minh, đã sửa cách đếm và kiểm lại, không phải lỗi package. `git diff --check` PASS.

## Phạm vi còn mở

- Không có bằng chứng CC đủ mạnh thì không suy ra period/phase; thiếu caption, CC tách/gộp khác nhau, sai/lệch pha hoặc audio-only không được tự động điền bằng modulo. Không tuyên bố giải quyết tất cả biến thể loop. Cần nghiệm thu phát/seek/restart giữa các chu kỳ ở video thực, đo CPU/RAM với video dài, và nghe đánh giá timing trên các ca gốc. R4/R5 giữ nguyên phạm vi.
- Chưa chạy app/Chrome/SMTC thật; không dùng dữ liệu âm thanh, lời bài hát thực hoặc log người dùng trong tài liệu. Không stage/commit/push do Git chỉ đọc, không phát hành hay ghi đè EXE/ZIP sản phẩm. Tiếp theo là Verify Milestone 2 và F3 theo plan, không gộp chúng vào kết quả Task 2.4.

**Theo dõi Verify Milestone 2:** [Báo cáo review](2027-01-02-stabilization-milestone2.md). Các test đã cam kết vẫn PASS, gate chung còn mở vì 2.1/2.2.

**Kết quả sau sửa review:** [Verify Milestone 2](2027-01-02-stabilization-milestone2.md) đạt gate tự động. Các regression vẫn PASS trong suite 302/302 sau sửa 2.1/2.2; không thay đổi thuật toán riêng của task. Nghiệm thu thật và commit còn mở.
