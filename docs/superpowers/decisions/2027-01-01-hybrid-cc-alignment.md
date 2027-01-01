# ADR · 2027-01-01 · Hybrid CC

Đã thống nhất với người dùng. Giữ chữ online khi khớp chắc, dùng giờ CC và giữ nguyên CC tại vùng mơ hồ. Lý do: timestamp của bản thu khác có thể sai dù nội dung đúng. Chuyển cả bài sang ASR làm mất chữ chuẩn. Ép nội suy tạo lệch qua đoạn cắt. Hoãn JumpDTW, không thêm ML và không dùng Prosody điều khiển caption clock. Đánh đổi: có thể thấy lỗi nhận dạng ASR ở đoạn chưa xác minh. Giữ chỉnh tay, không lưu transcript và cho phép phục hồi nguồn gốc. Xem lại quyết định khi có dữ liệu đối chiếu thực tế.

[Plan và tiến độ](../plans/2027-01-01-project2.5-adaptive-alignment.md)
