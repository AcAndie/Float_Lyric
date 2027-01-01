# Project 3 · Các dự án liên quan và bài học kiến trúc

> Cập nhật sau khi chốt mục tiêu: nghiên cứu này được giữ làm đối chiếu; không thực hiện spike model lúc này. Xem [ADR Adaptive Pacing](../decisions/2027-01-01-adaptive-pacing-scope.md), [audit](../investigations/2027-01-01-adaptive-pacing-audit.md) và [plan hiện hành](../plans/2027-01-01-project3-adaptive-pacing.md).

2027-01-01 · Nghiên cứu tài liệu công khai, không clone/tải/chạy model. Mốc Float Lyric `c6ba916`; working tree có tài liệu preflight chưa commit từ lượt trước. [Mục lục](../../README.md) · [Plan Project 3](../plans/2027-01-01-project3-preflight.md) · [Báo cáo preflight](../reports/2027-01-01-project3-preflight.md) · [Spec 2.5](../specs/2027-01-01-project2.5-adaptive-alignment-design.md).

## Phân biệt bài toán

- Lyric renderer: hiển thị text/timing đã có theo đồng hồ playback. Không chứng minh timestamp đến từ giọng hát thực.
- Offline alignment: biết toàn bộ audio/text, được phép nhìn tương lai và xử lý rồi mới xuất timing. RTF <1 không đồng nghĩa với độ trễ thấp khi chỉ nghe audio đã phát.
- Online alignment: tìm vị trí trong lời tham chiếu từ mẫu đã đến, chịu giới hạn lookahead và phải xử lý mất lock, seek, drop, sai bản. Đây là điểm cần tách riêng của Float Lyric.
- Live ASR: nhận dạng chữ chưa biết và có thể sửa kết quả tạm; không tương đương căn timing cho lời đã xác nhận.

## 1. Overlay/renderer

| Nguồn | Hợp đồng timing và cách xử lý | Liên hệ Float Lyric |
|---|---|---|
| [AMLL timing/lifecycle](https://github.com/amll-dev/applemusic-like-lyrics/blob/main/packages/docs/src/content/docs/en/guides/component/sequence.md), [formats](https://github.com/amll-dev/applemusic-like-lyrics/blob/main/packages/docs/src/content/docs/en/guides/lyric/formats.md) | Parse TTML, dùng playback progress để chọn lời, frame delta để chạy animation. Pause/resume/seek khác luồng cập nhật bình thường. LRC cơ bản chỉ có timestamp cấp dòng. | Giữ renderer nhận timeline thống nhất, không cho model trực tiếp đổi clock hoặc render loop. |
| [Better Lyrics providers](https://docs.betterlyrics.org/docs/providers), [extension](https://github.com/better-lyrics/better-lyrics/blob/master/README.md), [theming](https://docs.betterlyrics.org/theming) | Nhiều provider TTML/QQ/Kugou theo độ chi tiết; fallback giữa mốc âm tiết/từ, dòng và plain text, cache. Tài liệu mô tả hiển thị từ timing có sẵn, không xác nhận pipeline phoneme trực tiếp. | Dùng nguồn chính xác trước, degrade chất lượng theo chứng cứ. Tier 2 không bắt buộc chạy mọi bài. |
| [KaraokeBird](https://github.com/joshshiman/karaokebird), [GLrc](https://github.com/george-g-girgis/GLrc) | Tài liệu mô tả lấy bài đang phát qua Windows Media Controls và tìm `.lrc` qua provider; overlay theo mốc hiện có. | Cùng loại app; không có bằng chứng chúng giải quyết việc hát lệch LRC qua model acoustic trong tài liệu đã truy cập. |

## 2. Căn lyric offline bằng audio thật

### Rust + ONNX: [xycld/lyric-align](https://github.com/xycld/lyric-align/blob/main/README.en.md)

Đầu vào file audio và timeline cấp dòng; trả mốc chữ Trung hoặc từ Anh bằng CTC. Rust + ONNX, model tách khỏi repo. [Model card](https://huggingface.co/xycld/lyric-align-mms-fa) mô tả 315M tham số, output 50 frame/s. Model UINT8 khoảng 300 MB (FP32 khoảng 1,2 GB), license weights CC-BY-NC-4.0 trong khi code Apache-2.0. Gần nhất về stack nhưng không chứng minh phù hợp 35–65 MB, tiếng Việt, streaming hoặc nhạc remix. Không chọn model đó cho distribution mặc định. Trang source directory không mở được qua công cụ web; kết luận ở mức API, README và model card, không phải audit source.

### CTC/Viterbi tối ưu CPU: [LoggeL/turbo-lyrics](https://github.com/LoggeL/turbo-lyrics), [chi tiết thuật toán](https://github.com/LoggeL/turbo-lyrics/blob/main/docs/how-it-works.md)

- Tận dụng vocal stem tách sẵn, chạy align trực tiếp khi có lời; ASR chỉ là đường fallback. Encoder dùng một tập emissions theo bài/ngôn ngữ, DP đo xác suất theo token. Tận dụng năng lượng để bỏ nhạc dạo trong suy luận nhưng duy trì ánh xạ thời gian về bài gốc.
- Xử lý nốt kéo dài bằng score hold cho token hoặc blank, cho phép wildcard ở biên câu để chứa phần audio ngoài lyrics, giới hạn end theo vùng vocal. Gate gồm điểm từ, tỷ lệ điểm yếu, voicing, phần vocal bỏ sót và LRC drift; tác giả ghi rõ ngưỡng thử từ một bài và biến thể kiểm soát, chưa phải quy luật chung.
- Benchmark tự công bố trên Apple M5 Pro, một vocal stem 252s: nhánh có lời 13,8s (RTF 0,055; emissions 10,6s và DP 0,08s), ASR 42s (RTF 0,17) với ngôn ngữ biết trước. Đây là batch, chưa bao gồm tách vocal và không đo sai số so ground truth. Chưa xác nhận trên máy Windows mục tiêu.
- Đáng áp dụng: reuse model trong worker, giới hạn job/khi cần mới chạy, gate độc lập với đường DP, không ép text ở vùng không có bằng chứng. Không lấy threshold của repo làm mặc định Float Lyric.

### Căn chỉnh giọng hát: [UltrastarCreatorTool ADR](https://github.com/retotito/UltrastarCreatorTool/blob/main/docs/decisions/0002-forced-alignment-of-user-lyrics.md)

Nhóm tác giả chuyển từ ghép lời đã sửa với ASR transcript sang CTC trực tiếp trên lời đúng và vocal. Báo cáo nội bộ 6 bài/1.799 âm tiết: tỷ lệ lệch mốc tham chiếu trên 500ms 56,6% (WhisperX matching), 27,7% (MMS gốc), 6,8% (MMS fine-tune singing). Cùng đánh giá nội bộ, không suy rộng. Model tải riêng khoảng 1,2 GB, license weights non-commercial, pin revision và SHA256. Bài học: kiểm tra model trên giọng hát, không nội suy bừa các từ ASR bỏ sót; quản lý model/version riêng, không bê nguyên pipeline hoặc weights.

### Các phương án offline khác

- [auto-lrc](https://github.com/liu-xiaoran/auto-lrc): CNN-RNN/phoneme + DTW, tùy chọn tách vocal bằng Demucs (default bật). Tài liệu khuyến nghị GPU cho tốc độ phù hợp; công bố hỗ trợ zh/ja/ko/en/ru, chưa có tiếng Việt. Có bộ regression synthetic không cần model để tách kiểm thử thuật toán khỏi inference.
- [WhisperX](https://github.com/m-bain/whisperX): batch ASR rồi chạy acoustic aligner theo ngôn ngữ cho text nhận dạng, DP, CPU int8 hoặc GPU, giảm memory qua batch size. Tham khảo chuẩn timing, không cần ASR khi đã có lời đáng tin.
- [ASA ICASSP 2021](https://github.com/emirdemirel/ASA_ICASSP2021), [paper](https://arxiv.org/abs/2102.09202): tìm mốc từ quan trọng trước rồi căn từng đoạn ở pass sau, tránh RAM tăng theo cả recording. Repo yêu cầu môi trường Ubuntu/Docker và dung lượng đĩa lớn, nên học chiến lược chia đoạn chứ không tích hợp runtime đó.

## 3. Căn thật trong lúc phát

### [Real-time lyrics alignment (ICASSP 2024)](https://github.com/laurenceyoon/real-time-lyrics-alignment), [paper](https://arxiv.org/html/2401.09200v1)

- Offline chuẩn bị audio tham chiếu/timing/nốt từ symbolic score; online chuyển audio live thành chroma (cao độ theo nhóm bán âm) và phonetic posteriorgram (PPG), dùng Online DTW theo feature giữa hai audio. PPG ở đây không trực tiếp map text→phoneme, mà so acoustic feature ref/target.
- Input 16kHz, 25 frame/s, buffer audio 160ms và cửa sổ OLTW 3s trong nghiên cứu. Không đồng nhất buffer 160ms với latency end-to-end. Nghiên cứu 24 bài cổ điển giọng + piano, cùng chuẩn key, có audio tham chiếu. AAE trung bình tuyệt đối cấp nốt giọng 376ms, median 136ms với Chroma+Phoneme5; Chroma+MFCC5 là 453ms/144ms. Đây không phải word timestamp trên nhạc remix, không chứng minh đạt budget runtime; code CC-BY-NC-4.0.
- Giá trị cho Float Lyric: streaming, cập nhật vị trí gia tăng, kết hợp cue melody/vocal, kể cả đối chứng DSP không ML. Không giả định luôn có ref audio/score, không tìm/tải audio có bản quyền làm ref. Nếu chỉ có text thì dùng aligner hướng khác. Giữ hướng online audio-to-audio chỉ là tùy chọn nghiên cứu khi có reference do người dùng cung cấp hoặc trích được feature trước đó trong phiên hợp lệ.

### Live captions trên Windows: [EchoLine](https://github.com/coderconnoisseur/EchoLine)

Đây là tham chiếu vận hành thực tế cho capture → worker → overlay, không phải lyric aligner: WASAPI endpoint loopback, resample streaming 16kHz mono, Moonshine ASR, queue giới hạn backlog 3s và bỏ audio cũ khi không kịp, batch feed; cập nhật partial/final, chỉ commit prefix ổn định ở hai kết quả liên tiếp hoặc giữ đủ lâu. Benchmark do tác giả đo 266ms p50/438ms p95 sound-to-screen trên Ryzen 5 3550H với Moonshine Tiny (speech, máy idle). Không chứng minh ca hát/đa ngôn ngữ, không cung cấp timestamp theo media seek. Áp dụng nguyên lý: IPC/thread separation, bounded queue, reset, bỏ kết quả không còn hữu ích, đo tới frame thực tế; khi trễ giữ timing Project 2.5 thay vì lag hoặc lưu audio ra đĩa.

[whisper.cpp streaming example](https://github.com/ggml-org/whisper.cpp/blob/master/examples/stream/README.md) cũng dùng cửa sổ trượt và VAD theo audio đã tới. Không chọn decoder ASR nặng chỉ vì có ví dụ streaming.

## 4. Hướng đối chứng nhẹ cho tiếng Việt (chưa thử)

[sherpa-onnx forced alignment](https://k2-fsa.github.io/sherpa/onnx/forced-alignment/index.html) hỗ trợ acoustic GMM được train bằng Montreal Forced Aligner (MFA), trả phone/word tier; [gói chính thức](https://k2-fsa.github.io/sherpa/onnx/forced-alignment/models.html) được liệt kê cho Anh/Trung. Không đồng nghĩa streaming CTC và không có gói Việt trực tiếp trong danh sách đó.

[Vietnamese MFA](https://huggingface.co/MontrealCorpusTools/vietnamese_mfa) hỗ trợ forced alignment giọng nói Việt, CC-BY-4.0; [model docs](https://github.com/MontrealCorpusTools/mfa-models/blob/main/docs/source/acoustic/Vietnamese/Vietnamese%20MFA%20acoustic%20model%20v2_0_0a.md) xác nhận GMM-HMM và dialect Hà Nội/TP.HCM. [HF file tree](https://huggingface.co/MontrealCorpusTools/vietnamese_mfa/tree/main) báo tổng repo 70,2 MB (acoustic/dictionary/G2P cộng lại) — chưa xác nhận kích thước file model riêng. Cần kiểm tra chuyển đổi/compatibility, license từng artifact, G2P, giọng hát kéo dài, mixed audio. Không bỏ model CTC chỉ vì thấy GMM nhẹ; benchmark cả hai nếu phù hợp ngân sách.

## 5. Đề xuất cập nhật hướng khảo sát (chưa duyệt/spec/triển khai)

1. Giữ first pass 2.5 provider/CC + DSP; chỉ bật Tier 2 tại vùng line timing thiếu tin cậy, khi có lời/nguồn tham chiếu hợp lệ và đủ evidence acoustic. Không sửa word timestamps native tốt chỉ vì model trả kết quả.
2. Spike CTC trực tiếp trên đoạn audio đã phát với text biết trước và time prior. Windowed/banded search và wildcard/gap/abstain có giới hạn, theo dõi confidence + coverage + drift + vocal overlap; shadow mode trước khi apply. Chưa ấn định kích thước window hoặc threshold do chưa đo latency.
3. So model theo ngôn ngữ với (a) stock speech CTC, (b) singing-adapted CTC nếu được phép và đủ footprint, (c) GMM-HMM/MFA lightweight baseline, (d) baseline DSP/CC hiện có. Thử mixed audio trước và vocal-enhanced tùy chọn sau, không bắt buộc Demucs. Cân nhắc model pack theo ngôn ngữ thay vì một model đa ngôn ngữ lớn; hỏi người dùng trước nếu phải đổi scope.
4. Cửa sổ chỉ chứa audio quá khứ, worker bounded, generation/seek epoch, no backpressure vào capture. Trễ quá budget thì drop/abstain, giữ timing hiện tại. Tách clock media, latency inference và render. Chỉ áp dụng tại biên an toàn; ghi timing đã xác nhận nếu cache và cho phép cải thiện replay.
5. Đo RTF, p50/p95 sound-to-result/render, chất lượng onset/end, coverage, false matches, peak RAM, dung lượng tải/runtime. Phân speech, singing, mixed audio, remix/noisy, nhiều ngôn ngữ và video chapter. Các số nguồn trên không thể đối chiếu trực tiếp vì khác pipeline, máy và metric.

Không xác nhận repo nào trong danh sách đáp ứng đồng thời mọi ràng buộc Float Lyric. Chưa tải source/model, chưa audit toàn bộ mã các repo ngoài, chưa chạy benchmark, không chép dữ liệu lời/audio. Nghiên cứu chỉ bổ sung căn cứ cho P2–P4 của plan, không thay thế P1 nghiệm thu 2.5.

Cập nhật triển khai (2027-01-01): xem [báo cáo kiểm chứng Project 3](../reports/2027-01-01-project3-verification.md) để phân biệt phần đã sửa/test tự động với phần nghiệm thu còn thiếu.

Nghiên cứu bổ sung do người dùng cung cấp: *Đồng Bộ Nhịp Lời Realtime.docx* và *Kiến Trúc Adaptive Lyrics Alignment.docx*. Đối chiếu đề xuất với mã và phản hồi test tại [điều tra 6 ca](../investigations/2027-01-01-field-test-six-cases.md); chưa xác minh độc lập các nguồn tham khảo/khẳng định hiệu năng trong hai báo cáo.
