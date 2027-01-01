# ADR · 2027-01-01 · Hybrid CC

Đã thống nhất với người dùng. Giữ chữ online khi khớp chắc, dùng giờ CC và giữ nguyên CC tại vùng mơ hồ. Lý do: timestamp của bản thu khác có thể sai dù nội dung đúng. Chuyển cả bài sang ASR làm mất chữ chuẩn. Ép nội suy tạo lệch qua đoạn cắt. Hoãn JumpDTW, không thêm ML và không dùng Prosody điều khiển caption clock. Đánh đổi: có thể thấy lỗi nhận dạng ASR ở đoạn chưa xác minh. Giữ chỉnh tay, không lưu transcript và cho phép phục hồi nguồn gốc. Xem lại quyết định khi có dữ liệu đối chiếu thực tế.

[Plan và tiến độ](../plans/2027-01-01-project2.5-adaptive-alignment.md)

### Bổ sung sau test thực tế 2027-01-01

[Điều tra 6 ca](../investigations/2027-01-01-field-test-six-cases.md) chứng minh rủi ro CC thưa làm thay thế toàn bộ timed source. Giữ map Verified nếu hợp lệ; nếu Hybrid đầu ra ít hơn 75% số word bubble nguồn timed thì từ chối, không áp cho plain không có timing. Ngưỡng là đề xuất bảo thủ cần kiểm tra thực tế; không xác nhận map mới chỉ bằng tỷ lệ này. Với khối 3 câu distinctive exact lặp đủ chứng cứ và duy nhất trong source, không ép map đơn điệu; dùng Hybrid timeline video. Không thay DP để cho time map nhảy lùi; không tự khôi phục occurrence khi thiếu mốc. Xung đột hint offset studio/ratio được xử lý riêng trong fallback. [Plan](../plans/2027-01-01-project2.5-adaptive-alignment.md) · [Report](../reports/2027-01-01-project2.5-verification.md).

**R2b (2027-01-02):** chọn strict named remix ở catalog/provider, scope cache theo named suffix; Content ID chỉ được giữ quyền ưu tiên nếu không mâu thuẫn mạnh với cặp title/artist rõ (khác script không tự coi là sai). Giữ bản gốc làm reference; không coi bản remix khác là cùng edit. Rank plain theo chính plain body, fail-open lookup nhưng không cache negative khi một phần race thất bại. Giữ nguyên guard CC và DSP; không thêm provider hoặc model, không giả định chu kỳ từ duration video. Lý do, lựa chọn và giới hạn: [điều tra retest](../investigations/2027-01-01-field-test-six-cases.md), [plan](../plans/2027-01-01-project2.5-adaptive-alignment.md), [kiểm chứng](../reports/2027-01-01-project2.5-verification.md).
