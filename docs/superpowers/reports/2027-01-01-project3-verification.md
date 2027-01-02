# Project 3 — Báo cáo triển khai và kiểm chứng

2027-01-01 · Baseline Git `c6ba916`. Thay đổi working tree chưa commit.
[Mục lục](../../README.md) · [Plan](../plans/2027-01-01-project3-adaptive-pacing.md) · [Thiết kế](../specs/2027-01-01-project3-adaptive-pacing-design.md) · [Điều tra](../investigations/2027-01-01-adaptive-pacing-audit.md) · [ADR](../decisions/2027-01-01-adaptive-pacing-scope.md).

## Đo đối chứng tổng hợp (P1)

Package Rust 0.5.0; Windows; 205/205 test gốc chạy lại offline. Cấu hình máy qua CIM bị chặn. Release có sẵn trước lượt này 2.394.112 byte (không xác nhận commit của bản đó). Fixture VocalFrame 50 Hz, không phải audio/lyrics thật; 5 mốc độc lập mỗi nhóm; P90 nearest rank là mốc lớn nhất với n=5. Chỉ đo lịch parser và ứng viên DP, chưa đo UI/replay thực tế.

| Nhóm | Mốc | Lần đầu median/P90 ms | Ứng viên DP median/P90 ms | Kết luận |
|---|---:|---:|---:|---|
| Nhanh → chậm | 5 | 496 / 992 | 484 / 1024 | Đuôi xấu hơn |
| Chậm → nhanh | 5 | 324 / 668 | 276 / 976 | Đuôi xấu hơn |
| Đều | 5 | 72 / 144 | 36 / 36 | Cải thiện |
| Replay UI, nghe thật | — | — | — | Chưa đo |

Không đủ đại diện để chốt ngưỡng/coverage thực tế. Các ca ngắn, nhiễu, NaN, tiếng Việt và CJK/Anh có test nền riêng, chưa có bộ mốc nghe độc lập.

## Thay đổi và quyết định

| Vấn đề | Giải pháp và kiểm chứng |
|---|---|
| Writer vượt line, sửa hàng xóm | Tái hiện test đỏ rồi kiểm toàn bộ thứ tự/duration/biên trước ghi; chỉ ghi slice hiện hành. |
| Drift/cache/toggle mất lịch gốc | Snapshot timing của từ trong line thử ghi, giữ nguyên nội dung; phục hồi khi reset state; test snapshot exact, không parse lại LRC. |
| Cache cold lock | Key v3 gồm line bounds, source/candidate, CC key và map ổn định; offset sinh tự động bởi DSP không làm lệch identity tương đối. Test identity đổi biên/nguồn và giữ cold lock. |
| Chorus khác nhịp | Không truyền lịch sang câu giống chữ; cache v3 exact-only. Các test chorus cũ đổi kỳ vọng, test LRC export roundtrip vẫn giữ. |
| Seek cùng track | Epoch riêng cho event học từ; cập nhật nguồn/seek trước drain DSP. |
| Adaptive Pacing realtime | Không bật mới: synthetic chưa chứng minh cải thiện ổn định, không phá quyền nguồn. Giữ nguyên weighted parser, DP hậu nghiệm và Prosody. |

Chọn giữ phương án đơn giản: không thêm dependency, model, capture, clock, renderer, công tắc UI hay proposal realtime. Cache v2 không tương thích với v3, không dùng lại và không xóa cache người dùng. Nếu cần rollback bản mã, giữ source lyrics/map thủ công; cache v2 cũ vẫn có thể tồn tại, v3 được bỏ qua bởi bản cũ.

## Nghiệm thu

Tự động: xem kết quả cuối bên dưới. Thủ công: chưa thực hiện. Chờ nguồn được người dùng mở/cung cấp để hoàn tất P2.5, P1 và nghe 3 mode, cold/replay, seek/pause/buffering, tốc độ phát; đo tài nguyên và xác nhận nhịp/ngân/trọng âm. Không đánh dấu P3/P5 hoàn tất vì không có đủ bằng chứng.


## Đối chiếu trọng số tầng A (P3.1)

Mốc giả lập độc lập, không căn theo công thức trọng số; median đúng cho cả n chẵn, P90 nearest rank.

| Nhóm | Mốc | Parser ký tự median/P90 ms | Trọng số learner median/P90 ms |
|---|---:|---:|---:|
| Việt | 5 | 42/201 | 8/176 |
| Anh | 4 | 107/170 | 206/268 |
| CJK (token nhóm 2 chữ) | 3 | 103/107 | 103/107 |

Chưa đủ đại diện để chọn thay parser. Kiểm tra cold-lock theo key trước/sau, ghi/đọc file cache tạm, apply exact và rollback đều đạt. Cache v3 không serialize trường legacy chorus templates; vẫn đọc được cấu trúc nhưng bỏ bản v2 từ version gate.

## Tình trạng tự động cuối (trước release)

- 6 test P3 mới pass trên working tree, tổng 211/211 pass, 0 fail.
- Baseline test cache/learner cũ được điều chỉnh kỳ vọng exact-only và biên đúng; vẫn kiểm monotonicity, export Enhanced LRC roundtrip.
- Markdown: 126 liên kết nội bộ dạng .md, 0 hỏng; 8 tài liệu P3 không trailing whitespace hoặc ký tự thay thế UTF-8. `git diff --check` đạt; Git chỉ cảnh báo quy đổi newline LF/CRLF.
- Không thay extension/bridge/provider/renderer. Không dùng cache thật trong fixture P3, không lưu waveform/log/lời bài hát vào docs.

### Phiếu kiểm thử nghe (chưa chạy)

1. Dùng nguồn được phép có timing biết trước, không xóa cache thật; dành một fixture riêng/nguồn riêng để đối chiếu cold và replay. Không coi file release có sẵn trước lượt này là baseline Git xác nhận.
2. Chọn ít nhất 10 mốc kích hoạt độc lập mỗi bài, không ghi chữ/audio/log gốc. Phân nhóm nhanh, chậm, đều, kéo dài, điệp khúc hát khác nhịp; tách lỗi chuyển dòng/nhầm bản khỏi onset từ.
3. Chạy lần đầu/replay cùng nguồn, cùng cấu hình và tốc độ; ghi median/P90 của toàn bộ mốc đủ điều kiện kể cả mốc không đổi, số bỏ lỡ, coverage và số mốc xấu đi. Ghi lỗi visual riêng Kinetic/Karaoke/Scroll.
4. Bật/tắt CC, Audio DSP, Prosody; seek hai chiều, pause/resume, mute/buffering, chapter, chuyển bài, bật lại app. Xem P2.5/plan về các mục còn thiếu.
5. Nếu chỉ có một mẫu hoặc kết quả không rõ, không chốt ngưỡng hoặc bật B. Không dùng các số tổng hợp làm cam kết độ chính xác nghe thật.


### Giới hạn kỹ thuật còn mở

- Chưa chuyển provenance cue-only thành quyền học theo câu: mọi Hybrid vẫn được bảo vệ theo guard hiện tại. Không coi `Fallback` hay `Cue` là bằng chứng offset thật/không thật. Test vòng đời Hybrid chỉ có bộ nền P2.5, không phải việc đã nghiệm thu P3 trên Hybrid.
- Seek epoch chỉ áp dụng cho `LineWordsLearned`. Lock/hold/drift và clock tiếp tục dùng cơ chế 2.5/generation cũ; chưa thử sự kiện trễ thực với toàn pipeline.
- Cache warm-start exact có thể thay lịch lúc bật DSP giữa bài theo hành vi cũ; chưa xác nhận mốc vẽ an toàn trên Kinetic hoặc Karaoke. Với update hậu nghiệm trực tiếp, kiểm effective lyric time sau line.end_time trước ghi.
- Release build không chứng minh CPU/GPU/RAM, độ trễ worker hoặc trải nghiệm nghe. Chưa đo; không có claim tăng tốc/giảm lag.
- P3.1 không áp công thức mới và P4 không viết detector: kết quả fixture nhỏ có nhóm xấu đi, cần kiểm thử nghe trước. Lợi ích bản này là bảo vệ thời gian và tái dùng đúng kết quả học, không phải cam kết đã căn nhịp nhanh/chậm đạt ngưỡng trên bài thật.

## Kết quả cuối

| Kiểm tra | Kết quả |
|---|---|
| Rust test locked offline | 211/211 pass |
| Clippy all-targets, -D warnings | Pass |
| Release locked offline | Pass, 2 phút 47 giây |
| File release | native/target/release/float-lyric.exe |
| Kích thước | 2394112 byte |
| SHA256 | 5F6731F4316FAF4A987122FA8C0DEDDAD49A9565E33E56BEFC7E5C18A01836F7 |
| Git HEAD | c6ba916, working tree chưa commit |
| Thủ công | Người dùng chọn tự nghe sau; chưa thực hiện |
| Tài nguyên runtime | Chưa đo |

Kích thước bản trước có sẵn 2.394.112 byte không xác nhận Git; không coi chênh lệch đó là benchmark chính thức. Không cài, không mở overlay và không thay đổi cache dữ liệu người dùng. Bản A mở rộng Hybrid và B không bật do thiếu bằng chứng nghe; có thể tiếp tục từ các checklist chưa xong sau khi người dùng kiểm tra.

## Bổ sung kiểm tra thực địa (2027-01-01)

Người dùng đã báo 6 ca, xem [điều tra](../investigations/2027-01-01-field-test-six-cases.md). Triệu chứng mất lời/nhịp tổng thể và sai chữ được phân loại P2.5/provider; nhấn nhá video speech/music cần tách tracker và renderer khỏi pacing. Chạy lại 6/6 test mục tiêu pass; chưa xác nhận bản chạy, không có phép đo median/P90 thực địa hoặc tài nguyên. Không sửa source, không build lại. Bản release và kết quả tự động phía trên là lịch sử của lượt triển khai P3 trước, không phải xác nhận mới. P5 còn mở.

### Kiểm chứng tự động sau sửa R1–R3

- `cargo test --locked --offline --manifest-path native/Cargo.toml --quiet`: 216/216 pass (5 test mới so với 211/211 trước lượt này). Test đỏ được tái hiện cho sparse timed, reference speedup, exact repeat trong Hybrid, và tail repeat bị identity map bỏ qua; key cache bổ sung test riêng. `cargo clippy --locked --offline --manifest-path native/Cargo.toml --all-targets -- -D warnings`: pass.
- Không thử audio/video thật trong lượt này; R1 chỉ ngăn mất độ phủ nghiêm trọng, R2 chưa thay ranking/nguồn tìm, R3 repeat chỉ khi khối exact đủ chứng cứ. P3 prosody/DP chưa sửa, R4–R5 còn mở.

[Điều tra](../investigations/2027-01-01-field-test-six-cases.md). Kết quả trên bao gồm toàn suite P3 cũ, không chứng minh nhịp nội câu hoặc nhấn nhá trên bài thật đã cải thiện.

**Kết quả release cuối:** `cargo build --release --locked --offline --manifest-path native/Cargo.toml` pass (3 phút 23 giây). File `native/target/release/float-lyric.exe`, 2.408.448 byte (+14.336 byte so với bản P3 trước 2.394.112), SHA256 `57D9D0C6C6972DC26DADF3385D84028C31A47FB4C6879D87982269E2998146FB`; HEAD `c6ba916`, working tree chưa commit. `git diff --check` pass (cảnh báo LF/CRLF), 154 link nội bộ không hỏng. Không chạy app, không xóa cache, chưa đo hiệu năng/nhịp thật; người dùng thử bản release mới. Kết quả build trung gian đã dừng không dùng để nghiệm thu.

## R2b follow-up (2027-01-02)

Ở HEAD `c6ba916`, working tree chứa P3 và R2b: 220/220 test, Clippy -D warnings pass, release pass 1m54s, `native/target/release/float-lyric.exe` 2.413.056 byte, SHA256 `1BCE80EC88919B8D9306BBD913F2D1588D6D9812673B554AFFD726B12384F2B1`. Đây là kiểm chứng nguồn/identity/plain fallback, không xác nhận nhịp P3 hay prosody. Cool Kids được người dùng xác nhận ổn ở build R1–R3 trước; chưa retest exe mới, chưa nghe/đo các nhóm khác. [Plan P3](../plans/2027-01-01-project3-adaptive-pacing.md) · [điều tra retest](../investigations/2027-01-01-field-test-six-cases.md) · [report P2.5](2027-01-01-project2.5-verification.md). Bước tiếp theo retest R2b và nghiên cứu period loop / DSP false lock; giữ B hoãn.

## Ghi nhận quyết định phối hợp DSP–Hybrid CC (2027-01-02)

[ADR](../decisions/2027-01-01-adaptive-pacing-scope.md) bổ sung phân quyền Text/Timing, ưu tiên DSP có điều kiện cho timing suy ra, bảo vệ map/word offsets đã xác minh, một writer và fail-safe. Đây là ghi nhận thiết kế theo yêu cầu người dùng, **không phải tính năng đã triển khai**. [Plan P3](../plans/2027-01-01-project3-adaptive-pacing.md) tiếp tục mở P3.2–3.5 và P5; giữ B hoãn, không đánh dấu nghiệm thu chỉ vì 220/220 test ở build R2b. HEAD `c6ba916`, working tree trước lượt đã có source changes; lượt này chỉ docs, không chạy lại Rust/Clippy/release, không có số nghe hay tài nguyên mới. [Spec](../specs/2027-01-01-project3-adaptive-pacing-design.md) · [Audit](../investigations/2027-01-01-adaptive-pacing-audit.md) · [Retest](../investigations/2027-01-01-field-test-six-cases.md).


## A+ bước 1 — 2027-01-02 (HEAD c6ba916, working tree chưa commit)

Đối chiếu tài liệu [Gemini](../research/2027-01-02-adaptive-pacing-deep-research.md), thực hiện phạm vi nhỏ trong [ADR](../decisions/2027-01-01-adaptive-pacing-scope.md), [spec](../specs/2027-01-01-project3-adaptive-pacing-design.md), [audit](../investigations/2027-01-01-adaptive-pacing-audit.md), [plan](../plans/2027-01-01-project3-adaptive-pacing.md). Toàn bộ mốc dưới đây là giả lập độc lập, không có lời/audio người dùng. Đơn vị ms; P90 nearest rank là max nếu 5 mốc.

| Nhóm/số mốc | Đối chứng median/P90 | A+ median/P90 | Coverage/kết luận |
|---|---:|---:|---|
| Việt prior mới, 15 mốc / 3 câu | 182 / 306 (parser cũ) | 80 / 110 | 3/3 nội suy; giảm thiên lệch độ dài |
| Việt mẫu P1 cũ, 5 mốc | 42 / 201 (parser cũ), 8 / 176 (prior learner cũ) | 51 / 155 (chung) | Median xấu nhẹ so parser cũ và learner cũ, tail tốt hơn; không khẳng định thắng mọi câu |
| Anh mẫu P1 cũ, 4 mốc | Parser 107 / 170; learner 206 / 268 | Không đổi | Còn hạn chế |
| CJK mẫu P1 cũ, 3 mốc | 103 / 107 | Không đổi | Chưa đánh giá mora |
| Nghỉ giữa câu, 5 mốc | 256 / 628 (prior không warp) | 76 / 88 (warp) / 0 / 0 (DP peak giả lập chính xác) | 1/1; không phải đo pipeline thu âm |
| Nhanh→chậm 5 mốc | DP cũ 484 / 1024 | 496 / 992 (giữ parser) | 0/1; không sửa đúng nhịp nhưng tránh cache tail tệ |
| Chậm→nhanh 5 mốc | DP cũ 276 / 976 | 324 / 668 (giữ parser) | 0/1; tương tự |
| Đều 5 mốc | Parser 72 / 144; DP cũ 36 / 36 | 36 / 36 | 1/1; giữ lợi ích DP |

A+ bước 1 không đáp ứng toàn bộ Decision Gate trong báo cáo Gemini: n nhỏ, chưa có G1-G10 đủ, chưa đo false update rate thật, P90 chuyển nhịp vẫn cao, prior Anh/CJK chưa có cải tiến. Huber/corridor không chứng minh cải thiện riêng hai hướng đổi nhịp; sự cải thiện tail ở đó là abstention, không phải alignment tốt hơn. Chưa bật C/B, chưa mở Hybrid. Không có runtime data/CPU/GPU/RAM/P99 hay nghe thật. Mục tiêu trước là test bản dùng thử.

### Phiếu test thủ công A+

1. Thoát mọi Float Lyric đang chạy, mở native/target/release/float-lyric.exe sau xác nhận build. Không xóa cache tay: namespace mới tự tránh timing học cũ. Không bật bù trễ, chỉnh rate, đổi lyric khi đang so. Ghi nguồn lời + trạng thái DSP/Hybrid; nếu sai bài/mốc câu thì ghi lỗi upstream riêng.
2. Chọn bài LRC thường có câu tiếng Việt đều, có khoảng ngắt nội bộ và vài câu nhanh→chậm/chậm→nhanh. Ưu tiên ca Lãng đãng và ca lời nói trước đó như đối chứng cho từng nguồn; CC thật/Hybrid không phải ca học A+. Ghi thời điểm video (không chép lời), đầu/cuối câu đúng không, từ chạy trước/sau âm theo cảm nhận, nhấn nhá độc lập timing.
3. Nghe lần 1 chưa học, rồi tua về sau khi câu kết thúc; replay cũng phải thử khởi động lại sau khi hệ thống lưu cache đủ điều kiện. So câu đều/đoạn nghỉ/câu đổi nhịp. Ghi lỗi theo video ID, mốc thời gian, lần đầu/replay, mode/source, có giật/nhảy/lùi hay mất từ không. Không kết luận nếu sai lyric hoặc sai map.
4. Đối chứng Kinetic/Karaoke/Scroll, CC offset thật và toggle DSP, seek/pause/resume/chuyển bài; kiểm mốc câu kế tiếp không đổi. Retest Cool Kids, Wannabe loop/Speedup, Rap chậm thôi, Breakfast, Salt, Payphone, bài Nhật riêng cho source/loop, không xem A+ là sửa các ca upstream.

### Xác nhận tự động bản A+ bước 1

- 222/222 Rust test locked offline đạt (220 cũ + 2 fixture; test back-to-back giữ nguyên).
- Clippy locked offline all-targets -D warnings đạt. Lint items_after_test_module ở LRCLIB được xử lý bằng chuyển module test, không đổi logic.
- Release locked offline pass (1 phút 13 giây), native/target/release/float-lyric.exe, 2.416.640 byte, SHA256 E0FDC6D96E08E8FED03222F8C8B0D1F009B5AE2E491D15A1DC0D7831ABD3E545.
- git diff --check pass (cảnh báo LF/CRLF). HEAD c6ba916, working tree chưa commit. Không mở app, không chạy nhạc, không thay file cache cũ. Chưa đo tài nguyên và chưa nghiệm thu nghe thực tế.

**Bổ sung công cụ người thử (2027-01-02):** [nhật ký phản hồi và kiểm chứng gói portable](2027-01-02-tester-feedback-verification.md). Bản mới giữ A+, chỉ thêm snapshot chẩn đoán read-only và extension lưu/copy nhận xét. Hash release mới nằm trong báo cáo đó; kết quả nghe thực tế vẫn mở.

- [Đối chiếu sau v0.6.0 và kế hoạch sửa lỗi trước khi nghiệm thu P3](../plans/2027-01-02-stabilization.md).
