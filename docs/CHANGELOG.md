# Nhật ký kỹ thuật

- 2027-01-01 — Hoàn thiện [kế hoạch triển khai Project 3](superpowers/plans/2027-01-01-project3-adaptive-pacing.md) với phép đo lần đầu và phát lại, điều kiện bỏ qua tầng B, tiêu chí nghiệm thu và cách khôi phục.

- 2027-01-01 — Đổi phạm vi [Project 3 Adaptive Pacing](superpowers/plans/2027-01-01-project3-adaptive-pacing.md): DSP-first, hoãn model; [điều tra](superpowers/investigations/2027-01-01-adaptive-pacing-audit.md), [thiết kế](superpowers/specs/2027-01-01-project3-adaptive-pacing-design.md), [quyết định](superpowers/decisions/2027-01-01-adaptive-pacing-scope.md). Audit trên c6ba916, 205/205 Rust test, chưa sửa mã chạy/chưa nghiệm thu thủ công.

- 2027-01-01 · [Nghiên cứu repo tương tự Project 3](superpowers/research/2027-01-01-project3-related-projects.md): phân biệt batch/online, đối chứng forced alignment nhẹ, acceptance gate và giới hạn backlog. Chỉ bổ sung nghiên cứu vào preflight, chưa tích hợp model.
- 2027-01-01 · [Preflight Project 3](superpowers/plans/2027-01-01-project3-preflight.md) trên `c6ba916`: chạy lại baseline và kiểm tra ranh giới tích hợp Tier 2; chưa chọn model, chưa sửa mã chạy. [Báo cáo](superpowers/reports/2027-01-01-project3-preflight.md), còn nghiệm thu thủ công 2.5 và spike model.
- 2027-01-01 · [Project 2.5](superpowers/plans/2027-01-01-project2.5-adaptive-alignment.md) từ ea9fb2e đã có bản thử cục bộ. Thêm kiểm định hai chiều, Hybrid CC, xử lý nền, cache v2 và cảnh báo lệch DSP. Video compilation từng mất CC, còn bản remix khác cấu trúc gây nhảy thời gian. Xem nhật ký task và báo cáo trước khi tiếp tục.
- Project 2 · 0cead56 và ea9fb2e thêm Prosody, ba renderer và công tắc extension. [Plan](superpowers/plans/2026-12-31-project2-dsp-prosody.md).
- Project 1 · 9a08499 và 0202d47 tách state, củng cố reset và kiểm tra extension.

- 2027-01-01 - P3, working tree trên c6ba916: bảo vệ writer, rollback timing nguồn, cache v3 exact-only, ngăn học từ sau seek cũ. [Báo cáo](superpowers/reports/2027-01-01-project3-verification.md). Chưa nghiệm thu thủ công, chưa mở Hybrid hoặc tầng B.

- 2027-01-01 · [R1–R3 sau test thực địa](superpowers/investigations/2027-01-01-field-test-six-cases.md): chặn Hybrid giảm mạnh độ phủ timed, thêm chẩn đoán lookup nguồn lời, ưu tiên tỷ lệ reference Speed Up trước offset studio và nhận diện khối lặp exact có bằng chứng CC. Làm mới key CC map, giữ chỉnh tay. Chưa nghiệm thu nghe và chưa sửa prosody/pacing.

## 2027-01-02 — R2b identity/provider

- Phân biệt tên bản remix, khắc phục ưu tiên Content ID mâu thuẫn title/artist, tránh phạt nhầm ngôn ngữ khi chỉ có tiêu đề Latin; sửa rank plain và negative cache race chưa hoàn tất. [Điều tra retest](superpowers/investigations/2027-01-01-field-test-six-cases.md) · [Plan P2.5](superpowers/plans/2027-01-01-project2.5-adaptive-alignment.md) · [Report](superpowers/reports/2027-01-01-project2.5-verification.md). Chưa có xác nhận nghe thực tế; chưa giải quyết loop không có period và false-lock Salt.

- P3 (2027-01-02): [ghi nhận định hướng phối hợp DSP–Hybrid CC](superpowers/decisions/2027-01-01-adaptive-pacing-scope.md), trạng thái đề xuất chưa triển khai; [plan và checklist P3](superpowers/plans/2027-01-01-project3-adaptive-pacing.md) vẫn mở.


- 2027-01-02 — P3 A+ bước 1: prior Việt, DP hậu nghiệm bảo thủ với khoảng nghỉ và peak mơ hồ, cô lập cache. [Plan](superpowers/plans/2027-01-01-project3-adaptive-pacing.md) · [ADR](superpowers/decisions/2027-01-01-adaptive-pacing-scope.md) · [Report](superpowers/reports/2027-01-01-project3-verification.md). Chưa mở Hybrid/C/B hoặc nghiệm thu nghe.

- 2027-01-02 — Nhật ký phản hồi người dùng: nút ghi nhận mốc video, lịch sử cục bộ, copy báo cáo một/nhiều, kiểm chứng trạng thái app cùng tab/bài/mốc; gói portable ZIP và exe ngay gốc repo. [Plan](superpowers/plans/2027-01-02-tester-feedback.md) · [Report](superpowers/reports/2027-01-02-tester-feedback-verification.md). Extension 1.7.0, build label feedback1; chưa publish.

- 2027-01-02 — Chuẩn bị phát hành **v0.6.0**, Extension 1.7.0. [Release notes](releases/v0.6.0.md) · [Plan](superpowers/plans/2027-01-02-release-v0.6.0.md) · [Report](superpowers/reports/2027-01-02-release-v0.6.0-verification.md). Build/ZIP cục bộ đạt; chưa push/tag/release vì quyền Git và DNS. Chưa xác nhận thông báo bản mới trên app 0.5.0.
