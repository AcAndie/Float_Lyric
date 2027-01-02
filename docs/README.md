# Float Lyric · Tra cứu kỹ thuật

## Sau v0.6.0 · Kế hoạch sửa lỗi và tổ chức lại mã

[Kế hoạch tổng hợp, kiểm chứng và bản đồ tách file](superpowers/plans/2027-01-02-stabilization.md) · [Báo cáo Antigravity](superpowers/reports/audit-antigravity.md) · [Kiểm chứng và review Milestone 1](superpowers/reports/2027-01-02-stabilization-milestone1.md) · [Verify Milestone 2 — sửa lỗi và kiểm chứng cuối](superpowers/reports/2027-01-02-stabilization-milestone2.md). Đã triển khai Đợt 0–1 và [tách runtime F2](superpowers/reports/2027-01-02-stabilization-f2.md); [Task 2.1: metadata, phiên bản và cache](superpowers/reports/2027-01-02-stabilization-task-2.1.md), [Task 2.2: parser, xuất LRC, đa ngôn ngữ](superpowers/reports/2027-01-02-stabilization-task-2.2.md), [Task 2.3: timeline, loop/cut, lưu LRC](superpowers/reports/2027-01-02-stabilization-task-2.3.md) và [Task 2.4: CC alignment, jitter và loop](superpowers/reports/2027-01-02-stabilization-task-2.4.md) đã triển khai; Verify Milestone 2 đã sửa 4 phát hiện review và chạy lại: gate tự động PASS (302/302 Rust); F3, nghiệm thu thủ công và Đợt 3 vẫn mở.

[Changelog](CHANGELOG.md) · Mỗi thay đổi quan trọng nối từ vấn đề đến quyết định, triển khai và kiểm chứng.

## Project 2.5 · Đồng bộ lời thích ứng

- [plan](superpowers/plans/2027-01-01-project2.5-adaptive-alignment.md)
- [spec](superpowers/specs/2027-01-01-project2.5-adaptive-alignment-design.md)
- [research](superpowers/research/2027-01-01-alignment-research.md)
- [investigation](superpowers/investigations/2027-01-01-remix-sync-drift.md)
- [decision](superpowers/decisions/2027-01-01-hybrid-cc-alignment.md)
- [report](superpowers/reports/2027-01-01-project2.5-verification.md)

## Nền tảng
- Audio DSP [Thiết kế](superpowers/specs/2026-12-29-audio-dsp-sync-design.md) · [M1](superpowers/plans/2026-12-29-audio-dsp-sync-milestone1.md) · [M2](superpowers/plans/2026-12-29-audio-dsp-sync-milestone2.md)
- Project 1 [Thiết kế](superpowers/specs/2026-12-31-project1-scope-trim-design.md) · [Plan](superpowers/plans/2026-12-31-project1-scope-trim.md)
- Project 2 [Thiết kế](superpowers/specs/2026-12-31-project2-dsp-prosody-design.md) · [Plan](superpowers/plans/2026-12-31-project2-dsp-prosody.md)

## Project 3 — Adaptive Pacing (DSP-first)

- [Plan hiện hành](superpowers/plans/2027-01-01-project3-adaptive-pacing.md) — [Thiết kế](superpowers/specs/2027-01-01-project3-adaptive-pacing-design.md) — [Điều tra mã](superpowers/investigations/2027-01-01-adaptive-pacing-audit.md) — [Quyết định](superpowers/decisions/2027-01-01-adaptive-pacing-scope.md).
- Lịch sử thay phạm vi (Tier 2 model hoãn): [Plan chuẩn bị](superpowers/plans/2027-01-01-project3-preflight.md) — [Báo cáo preflight](superpowers/reports/2027-01-01-project3-preflight.md) — [Nghiên cứu dự án tương tự](superpowers/research/2027-01-01-project3-related-projects.md).

- [Báo cáo triển khai và kiểm chứng P3](superpowers/reports/2027-01-01-project3-verification.md) (tự động và phần nghe còn thiếu).

- [Điều tra 6 ca test thực tế và thứ tự xử lý tiếp](superpowers/investigations/2027-01-01-field-test-six-cases.md) — kết quả người dùng, đối chiếu hai báo cáo Gemini, mở lại các lỗi độ phủ P2.5 trước Pacing.

- [Prompt Deep Research bổ sung cho R3b/R2/R4](superpowers/research/2027-01-02-field-test-followup-research-prompts.md): loop dài, tìm/ghép lời đúng, DSP/nhấn nhá.

- [Định hướng hợp nhất timing DSP–Hybrid CC, ưu tiên có điều kiện](superpowers/decisions/2027-01-01-adaptive-pacing-scope.md#bổ-sung-quyết-định--phối-hợp-hybrid-cc-và-dsp-2027-01-02) (ghi nhận thiết kế, chưa triển khai; P3 chưa đóng).

- [Prompt nghiên cứu Adaptive Pacing chuyên biệt (2027-01-02)](superpowers/research/2027-01-02-adaptive-pacing-deep-research.md): nhịp lần đầu, phân phối thời lượng đa ngôn ngữ, prosody/visual. Liên kết plan hiện hành; chưa triển khai runtime.


- [A+ bước 1 — kết quả Deep Research và triển khai thử (2027-01-02)](superpowers/research/2027-01-02-adaptive-pacing-deep-research.md#kết-quả-nhận-lại--2027-01-02) · [Kiểm chứng và phiếu nghe](superpowers/reports/2027-01-01-project3-verification.md) (chưa nghiệm thu thủ công).

## Phản hồi người dùng thử

- [Plan / thiết kế / quyết định nhật ký thử nghiệm](superpowers/plans/2027-01-02-tester-feedback.md) · [Kiểm chứng và gói portable](superpowers/reports/2027-01-02-tester-feedback-verification.md).

## Phiên bản v0.6.0

- [Ghi chú phiên bản](releases/v0.6.0.md) · [Plan phát hành và kiểm tra thông báo](superpowers/plans/2027-01-02-release-v0.6.0.md) · [Kiểm chứng](superpowers/reports/2027-01-02-release-v0.6.0-verification.md).
