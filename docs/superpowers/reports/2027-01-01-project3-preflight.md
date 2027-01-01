# Project 3 · Báo cáo kiểm tra trước triển khai

> Cập nhật phạm vi: đây là baseline preflight lịch sử, model được hoãn theo [ADR Adaptive Pacing](../decisions/2027-01-01-adaptive-pacing-scope.md). Tiếp tục tại [plan mới](../plans/2027-01-01-project3-adaptive-pacing.md) và [audit](../investigations/2027-01-01-adaptive-pacing-audit.md).

2027-01-01 · [Mục lục](../../README.md) · [Plan chuẩn bị](../plans/2027-01-01-project3-preflight.md) · [Báo cáo 2.5](2027-01-01-project2.5-verification.md) · [Spec 2.5](../specs/2027-01-01-project2.5-adaptive-alignment-design.md) · [Roadmap Project 2](../specs/2026-12-31-project2-dsp-prosody-design.md).

**Kết luận:** GO cho chuẩn bị và spike cô lập; chưa GO tích hợp Tier 2 vào bản chính. Baseline tự động sạch; chưa chứng minh lợi ích/footprint model trên nhạc thật, chưa hoàn tất nghiệm thu thủ công 2.5.

Tiếp nối khảo sát: [các repo/dự án tương tự](../research/2027-01-01-project3-related-projects.md) phân biệt batch với real-time, thêm ứng viên đối chứng GMM-HMM/MFA và kỹ thuật bounded worker/acceptance gate; vẫn chưa quyết định model.

## 1. Xác nhận tự động lần này

| Kiểm tra | Kết quả |
|---|---|
| Git trước kiểm tra | working tree sạch, HEAD = origin/main cục bộ `c6ba91600cf2057e6796bf5f44d90a90165e12ee`; không fetch remote |
| Toolchain | Rust/Cargo 1.101.0, stable x86_64-pc-windows-msvc, Node 24.15.0 |
| `cargo test --locked --offline --manifest-path native/Cargo.toml --quiet` | 205/205 PASS |
| `cargo clippy --locked --offline --manifest-path native/Cargo.toml --all-targets -- -D warnings` | PASS |
| `cargo build --release --locked --offline --manifest-path native/Cargo.toml` | PASS, exe 2.394.112 byte (~2,28 MiB) |
| Release test `synthetic_alignment_cost` | 300s/5 nguồn 17,94ms; 900s/5 nguồn 24,80ms, PASS |
| 4 `node --check`, playback-clock, tracklist-cc | PASS |
| Inline extension verify từ workflow release | PASS |
| SHA256 | ZIP hiện có và exe release khớp `dist/SHA256SUMS.txt`; không đóng gói lại |
| `git diff --check` trước sửa docs | PASS |

Máy kiểm tra: i9-13900H, 20 logical processors (thông tin registry/environment), Windows build 26300, AMD64. CIM bị từ chối truy cập nên chưa xác minh RAM/GPU bằng CIM. Không đại diện cho các máy yếu mục tiêu. Benchmark tổng hợp này chỉ đo Project 2.5, không đo inference hay RAM.

## 2. Điểm nối và rủi ro tích hợp được thấy trong code

| Vị trí | Đã có | Cần giải quyết trong spec/spike |
|---|---|---|
| `audio_capture.rs` | WASAPI process-tree loopback 48 kHz stereo float, `process_pcm_chunk`, DSP 50 Hz | Lấy PCM từ đúng điểm hiện có, resample theo model (thường 16 kHz mono), ring buffer/hàng đợi giới hạn và không chặn luồng capture. Không đưa feature prosody 50 Hz vào model yêu cầu waveform. |
| `audio_capture.rs` (`drain_capture_packets`, `process_pcm_chunk`, `sync_clock`) | `GetBuffer` bỏ qua device/QPC position, mốc cuối chunk ước từ clock −30ms; seek reset DSP nhưng không có epoch inference riêng | Đo và xác nhận timestamp đầu/cuối, discontinuity, độ trễ thiết bị, giới hạn drift; epoch cho seek/rate/discontinuity và map thời gian mẫu → media. Chưa kết luận có lỗi hiện tại; độ chính xác cũ không đủ để mặc định cho Tier 2. |
| `state/mod.rs`, `state/types.rs` | Gate playback/visibility/privacy, mode `ProsodyOnly` không clone lines, `track_gen` | Tier 2 phải chạy độc lập với `prosody_enabled` nhưng khóa theo master Audio DSP; không chỉ thêm model vào `ProsodyOnly` vì mode này thiếu lời đầu vào và session key không đầy đủ. Kiểm soát hủy job và reset. |
| `state/alignment.rs`, `align.rs` | Worker CC, cache v2, Hybrid CC, xác minh ứng viên, generation và fingerprint | Giữ worker CC độc lập; Tier 2 refinement chỉ trên timeline hợp lệ, không tranh quyền với Project 2.5. `LineTimingSource` thực tế chỉ có `WordOffsets/Cue/Fallback`; spec 2.5 mô tả enum chi tiết hơn. Cần provenance ở cấp từ khi thêm Tier 2 (không suy diễn đã tồn tại). |
| `lrc.rs`, `clock.rs`, `state/events.rs`, `dsp_sync.rs` | `SyncedLine`, `LyricWordBubble`, `LyricTimeMap`, học từ và lan truyền chorus | Giữ văn bản, ID/biên UTF-16 và bản dịch; tách media time / lyric time, chuyển đổi đúng một lần; giữ mốc thủ công/native word timing. Không dùng nguyên luồng học DSP vì nó lan truyền chorus và có thể ghi cache nhầm. Tier 2 cần confidence/nguồn và cache version riêng. |
| `config.rs`, `state/remote.rs`, `bridge_http.rs`, extension, `release.yml` | Master privacy, checkbox prosody, xác thực origin, gói ZIP core, kiểm thử CI | Opt-in riêng và trạng thái thiếu model/đang chạy/fallback; không tăng quyền extension. Model/runtime tùy chọn, pin phiên bản + SHA256 + giấy phép, phân phối riêng. CI test core OFF, mock backend, integration có model theo cách được cấp quyền; kiểm tra thiếu/hỏng file, xóa/tắt trong khi chạy. |

**Rủi ro nội tại:** process-tree loopback không tách từng tab, nên âm thanh từ tab khác hoặc nhiều stream có thể tạo match giả. Giảm bằng gate tin cậy/khớp nguồn và fallback; chưa có bằng chứng có thể giải quyết hoàn toàn bằng model. Với loopback chỉ có audio đã phát, căn từ bằng cửa sổ tương lai không thể trả kết quả trước khi mẫu đó tới; cần chốt mục tiêu độ trễ trên lượt đầu vs replay. Không kéo audio từ YouTube để làm đường tắt.

## 3. Khảo sát model/runtime ban đầu (chưa tải, chưa benchmark)

Roadmap nêu 35–65 MB offline. Chưa tìm được ứng viên đã được xác nhận đáp ứng toàn bộ: đa ngôn ngữ, căn từ/âm vị trong ca hát, CPU Windows và đúng ngân sách. Kích thước dưới đây là do nguồn công bố, không phải dung lượng tổng gói cài.

| Hướng | Bằng chứng và giới hạn | Đề xuất |
|---|---|---|
| CTC logits + DP/Viterbi | [TorchAudio multilingual forced alignment](https://docs.pytorch.org/audio/main/tutorials/forced_alignment_for_multilingual_data_tutorial.html): căn transcript đã biết; chuẩn hóa/romanization phụ thuộc ngôn ngữ. Tài liệu có cảnh báo API deprecated. | Ưu tiên nguyên lý, không chọn PyTorch/TorchAudio làm dependency bản core. |
| Wav2Vec2 phoneme | [Model card gốc](https://huggingface.co/facebook/wav2vec2-lv-60-espeak-cv-ft) là model large, input 16kHz, Apache-2.0; [bản ONNX int8 cộng đồng](https://huggingface.co/duyentq/sonari-wav2vec2-phoneme-int8) công bố 355.352.992 byte. | Tham chiếu chất lượng, không mặc định đạt budget hoặc đủ ngôn ngữ/hát. Cần kiểm tra giấy phép artifact chuyển đổi riêng. |
| Zipformer small CTC zh | [Sherpa-ONNX](https://k2-fsa.github.io/sherpa/onnx/pretrained_models/online-ctc/zipformer-ctc-models.html) công bố `model.int8.onnx` 25M + tokenizer, chỉ hỗ trợ tiếng Trung. | Có thể spike CTC nhỏ cho một ngôn ngữ, không đáp ứng đa ngôn ngữ. |
| Dolphin multilingual CTC base | [Sherpa-ONNX](https://k2-fsa.github.io/sherpa/onnx/Dolphin/pretrained.html) công bố int8 model 99M, đã vượt 65 MB chưa tính runtime. | Chỉ tham chiếu/benchmark nếu được duyệt nới ngân sách; kiểm tra ngôn ngữ, license, timestamp logits. |
| Backend ONNX Runtime CPU + Rust DP | [ONNX Runtime quantization](https://onnxruntime.ai/docs/performance/model-optimizations/quantization.html): int8 có thể ảnh hưởng chất lượng và tăng overhead trên phần cứng cũ. | Spike backend tùy chọn và đo tổng footprint; không thêm crate vào core trước quyết định. |

Đối chiếu các phương án: (A) tiếp tục Tier 1 là đối chứng nhẹ, không cần model; (B) encoder CTC giới hạn cửa sổ theo text/time map, có cơ chế từ chối là ưu tiên khảo sát phù hợp roadmap; (C) ASR nhận dạng tự do + đối chiếu transcript tăng phạm vi, có nguy cơ tự thay chữ, không chọn mặc định. Tất cả đều chưa là thiết kế được duyệt. Cần thử bằng dữ liệu âm thanh gốc/được phép, tách speech và singing; so lỗi căn thời gian, coverage và false matches, không chỉ WER hay logit score. Không lấy dữ liệu âm nhạc có bản quyền từ bên ngoài để làm test corpus.

## 4. Chưa xác nhận thủ công / housekeeping

- Các mục kiểm tra video thực, popup, CPU/GPU/RAM trong [báo cáo Project 2.5](2027-01-01-project2.5-verification.md) vẫn mở. Không dùng thời gian theo CC làm ground truth âm thanh.
- Rà lại 7 phát hiện Minor của Project 2.5. Đặc biệt đánh giá fingerprint ổn định qua nâng toolchain, xử lý CJK clip chapter và báo `needCaptions` Showcase trước khi tạo cache/model pipeline mới. Không tự nâng tất cả thành lỗi chặn và chưa sửa.
- README root vẫn ghi 182 test ở ví dụ build trong khi hiện tại 205. Các claim tài nguyên (CPU khi pause, RAM WARP, v.v.) cần phép đo nếu đưa thành mục tiêu so sánh Tier 2. Chưa xác minh thủ công trong lần này.
- Chưa kiểm tra cài mới từ ZIP trên Windows sạch, chưa có spec/model prototype, không tải model hay thay đổi dependency. Tiếp tục theo P1/P2 của [plan](../plans/2027-01-01-project3-preflight.md).
