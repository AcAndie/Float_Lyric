# Project 3 · Plan chuẩn bị (Preflight)

> **Đã thay phạm vi (2027-01-01):** [Plan Adaptive Pacing DSP-first](2027-01-01-project3-adaptive-pacing.md) là plan hiện hành; [ADR](../decisions/2027-01-01-adaptive-pacing-scope.md) và [audit](../investigations/2027-01-01-adaptive-pacing-audit.md). Giữ preflight này làm lịch sử. P1 chuyển sang plan mới; P2–P5 theo model hoãn, không còn là checklist cần thực hiện.

2027-01-01 · Chưa phê duyệt thiết kế triển khai. Mốc Git kiểm tra: `c6ba916` (main và origin/main cục bộ cùng trỏ tới mốc này). Chỉ chuẩn bị, chưa thay đổi mã chạy, tải model hay thêm dependency.

[Mục lục](../../README.md) · [Roadmap Project 1](../specs/2026-12-31-project1-scope-trim-design.md) · [Roadmap Project 2](../specs/2026-12-31-project2-dsp-prosody-design.md) · [Plan 2.5](2027-01-01-project2.5-adaptive-alignment.md) · [Báo cáo preflight](../reports/2027-01-01-project3-preflight.md)

[Nghiên cứu repo/dự án tương tự](../research/2027-01-01-project3-related-projects.md) — tham chiếu bổ sung cho P2–P4, chưa phải quyết định triển khai.

## Mục tiêu

Tier 2 tùy chọn: căn thời gian từ/âm vị cục bộ theo audio và văn bản đã biết, dựa trên nền Project 2/2.5. Roadmap gốc đặt mục tiêu khoảng 35–65 MB offline; chưa xác nhận mô hình thực tế đáp ứng. Không thay thế lyrics provider, không nhận dạng tự do thành chức năng chính, không làm lại renderer hoặc sửa đồng hồ phát để bám giọng.

## Checklist và cổng quyết định

- [x] P0 · Kiểm tra Git, đọc tài liệu đang dùng, chạy lại regression tự động, preflight tích hợp và khảo sát nguồn model. Xem báo cáo.
- [x] P0b · Nghiên cứu cách các overlay, offline aligner, online alignment và live-caption worker xử lý timing, độ trễ, tài nguyên. Ghi rõ khác biệt giữa batch/online và nguồn số đo; chưa xác nhận model đáp ứng budget.
- [ ] P1 · Xác nhận Project 2.5 trên audio/video thực: hai video nghiệm thu của plan 2.5 do người dùng mở, cả ba mode, ≥10 mốc nghe độc lập/bài; đo sai số so giọng thật, seek/pause/remix/chapter, popup, RAM/CPU/GPU và độ trễ. Không chép lời/audio/log vào docs. Dùng kết quả làm đối chứng Tier 2.
- [ ] P2 · Chốt yêu cầu người dùng: ưu tiên tiếng Việt/Anh/Trung hay thêm ngôn ngữ, lời hát hay lời nói, đồng bộ ngay lượt đầu hay cải thiện lần phát lại; định nghĩa 35–65 MB là model hay tổng gói runtime+model, và ngân sách CPU/RAM trên máy yếu. Không giải quyết mâu thuẫn bằng tự ý tăng dung lượng hay trì hoãn overlay.
- [ ] P3 · Spike cô lập: lựa chọn model/backend có quyền phân phối, tokenizer thích hợp, xuất logits theo thời gian, đo thực tế chất lượng/RTF, thời gian load, RAM đỉnh và dung lượng model + runtime. Dùng chủ yếu giọng nói và audio gốc/được phép cung cấp có mốc từ độc lập; chưa ghép UI. So sánh ít nhất với baseline DSP/CC. Nếu không đạt thì dừng, xin đổi phạm vi hoặc tiếp tục Tier 1.
- [ ] P4 · Hoàn thiện spec/decision và review: timestamp PCM, quy ước time domain, resample, worker giới hạn, generation + seek epoch, quyền sở hữu timing, cache phiên bản, ngắt/cancel, bảo mật model, fallback. Link hai chiều giữa plan/spec/decision/report khi tạo.
- [ ] P5 · Chỉ khi P1–P4 đạt và người dùng duyệt spec mới triển khai Project 3 theo task nhỏ có test; mặc định OFF, bản core không phụ thuộc model. Không cấp phát/suy luận ở render hoặc capture loop, không ghi PCM/logits vào đĩa.

## Đề xuất tiêu chí nghiệm thu cần duyệt ở P2–P4

- Bản core tắt Tier 2 chạy như mốc hiện tại, không phát sinh capture bổ sung hoặc inference Tier 2, không model hay DLL bắt buộc, 205 test hiện có không hồi quy. Thiếu/sai checksum hay lỗi load thì tự fallback an toàn.
- Đo onset/end từng từ bằng mốc độc lập; báo median/P90, coverage, tỷ lệ cập nhật sai, từ bỏ khi thiếu bằng chứng. Đề xuất thử median ≤150ms và P90 ≤350ms trên vùng được chấp nhận (không phải kết quả đã đo), không bỏ qua coverage; không kém baseline ở vùng ngoài phạm vi. Đặt ngân sách sai/false positive và coverage cụ thể sau baseline. So sánh giọng nói/giọng hát riêng, kể cả nhạc nền và nhiễu.
- Đề xuất RTF <1 (thời gian xử lý / thời lượng audio) nếu cần gần real-time; ghi cả thời gian chờ cửa sổ + queue + inference + áp dụng. Đo P95, peak working set, tổng gói tải, CPU khi đang phát và khi nghỉ trên CPU máy yếu; chưa chốt trần RAM/CPU.
- Kết quả chỉ có hiệu lực cho đúng track, chapter, nguồn, nội dung, map và epoch trước/sau seek; không ghi đè override/map tay, không warp lần hai, không thay chữ, không lặp timestamp điệp khúc giả định. Khi không đáng tin: giữ timing trước đó, không hạ độ tin cậy của nguồn xác minh.
- Kiểm tra tốc độ phát, drop, lặp, seek lui, buffering, quảng cáo, đổi chapter/track/nguồn/ngôn ngữ, pause/ẩn/fullscreen, tắt riêng prosody và tắt master Audio DSP, lỗi model, nhiều tab. Cache chỉ lưu timing/meta cần thiết, có provenance, phiên bản model và giới hạn dung lượng.

## Nhật ký tiếp tục

- P0 · Hoàn thành preflight trên `c6ba916`: 205/205 Rust, Clippy, build release, benchmark 17,94 ms/24,80 ms, 4 JS syntax, 2 Node tests, inline CI verify và SHA256 gói hiện tại đều đạt. Kiểm tra liên kết docs nội bộ và `git diff --check` sau cập nhật docs đạt. CIM không truy cập được; dùng thông tin registry/environment để xác nhận máy kiểm tra i9-13900H, Windows build 26300. Chưa có kiểm thử model hay video thực và chưa xác nhận hiệu năng máy yếu. Sai khác: README còn ghi 182 test ở hướng dẫn build, spec 2.5 mô tả provenance nhiều loại hơn enum runtime; ghi nhận trong báo cáo, chưa thay logic. Tiếp P1 và P2; không tự coi Project 2.5 đã nghiệm thu thủ công.
- P0b · Đọc tài liệu công khai AMLL/Better Lyrics/overlay, lyric-align Rust, turbo-lyrics, UltraStar, WhisperX, auto-lrc, nghiên cứu ICASSP 2021/2024, EchoLine và sherpa/MFA. Phát hiện: batch nhanh không bảo đảm online latency; cần gate riêng, giới hạn backlog, model singing và đối chứng GMM-HMM tiếng Việt. [Nghiên cứu](../research/2027-01-01-project3-related-projects.md). Kiểm tra link docs nội bộ và `git diff --check` đạt. Không chạy lại test code vì chỉ sửa docs, không tải model, chưa thử external code. Vẫn tiếp P1/P2, rồi spike P3 theo yêu cầu đã chốt.
- P0c — Người dùng thống nhất mục tiêu nhanh/chậm, nhấn và ổn định, thay Tier 2 bằng DSP-first. Audit mã và chạy lại 205/205 test ở c6ba916; chưa kiểm tra nghe thực tế, chưa sửa production code. Tiếp tục checklist ở [plan mới](2027-01-01-project3-adaptive-pacing.md), không chạy spike model cũ.
