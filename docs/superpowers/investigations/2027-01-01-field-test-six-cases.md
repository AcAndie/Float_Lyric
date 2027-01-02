# Điều tra sau test thực tế — 6 video (P2.5 / P3)

2027-01-01 · HEAD `c6ba916`, working tree P3 chưa commit. [Mục lục](../../README.md) · [Plan 2.5](../plans/2027-01-01-project2.5-adaptive-alignment.md) · [Plan P3](../plans/2027-01-01-project3-adaptive-pacing.md) · [Spec P3](../specs/2027-01-01-project3-adaptive-pacing-design.md) · [Audit P3](2027-01-01-adaptive-pacing-audit.md) · [ADR P3](../decisions/2027-01-01-adaptive-pacing-scope.md) · [Report P3](../reports/2027-01-01-project3-verification.md) · [Report 2.5](../reports/2027-01-01-project2.5-verification.md) · [Research](../research/2027-01-01-project3-related-projects.md).

## Quan sát thủ công do người dùng cung cấp

Chỉ ghi ID video, nguồn hiện trên popup và triệu chứng tổng hợp. Chưa xác nhận hash bản chạy, cài đặt, cache, số liệu onset hoặc thời gian chi tiết. Không tải audio/CC/lời của video, không chép log hay lời vào hồ sơ.

| ID | Quan sát | Phân loại |
|---|---|---|
| `F7XrheGFiVY` | Speedup, lời chậm, phần lặp sau không hiện, nhịp báo 1x | P2.5: phiên bản, rate, cấu trúc lặp. Chưa có chẩn đoán nguồn |
| `8FIFEt-pl40` | Cool Kids Sped Up; NetEase YRC; Hybrid CC 4/11; mất lời ở phần CC không có nội dung | P2.5: suy giảm độ phủ. Cơ chế trong mã xác nhận, nguyên nhân từng cue chưa đo |
| `u4XSH6x8Kd8` | Video lời nói, CC en; nhấn nhá nghe rõ nhưng overlay chưa thể hiện rõ | P2/P3: prosody / renderer, chưa đo timing |
| `ZpPBozhojuo` | Lãng đãng; LRCLIB; DSP đang lắng nghe; nhấn nhá chưa rõ | P2.5: trạng thái lock/learn cần chẩn đoán; P2/P3 prosody |
| `CwZg9mWKkNY` | Rap Chậm Thôi; CC Auto vi; người dùng nhận thấy nhiều lỗi chính tả, biết có lời trên web | Chọn nguồn nội dung / provider, không phải pacing |
| `syt0aVSEL7E` | Breakfast; CC Auto vi ngay cả với tìm thủ công, tương tự ca trước | Chọn nguồn nội dung / provider, không phải pacing |

## Đối chiếu mã

1. **Hybrid thiếu độ phủ:** `align.rs::hybrid_cc` tạo span theo token CC, nhận câu từ online nếu khớp, fallback từ cue. Không có đường tạo span cho câu online ngoài token CC. `total_lines` là `synced.lines.len()`, không phải số câu ứng viên gốc. `state/alignment.rs::evaluate` thử map toàn cục trước, sau đó chấp nhận Hybrid có ít nhất một câu khớp (có ngoại lệ zero-match khi timed CC và bằng chứng ứng viên khác đạt điều kiện). Khi apply, thay hoàn toàn lines/bubbles và map identity. Vậy `4/11` chỉ cho biết 4 câu online trong 11 câu đầu ra; không có nghĩa đã tìm được 11 câu trên toàn bài. Không suy ra chất lượng YRC gốc, số câu bị mất hoặc lỗi chính xác của video từ chỉ số này.
2. **Lặp cấu trúc:** `run_piecewise_monotonic_dp` cấm `p.line_idx >= cur.line_idx` và token giao nhau. Một câu nguồn không thể dùng lại cho occurrence mới trong cùng đường đi. CC có thể giữ chữ fallback của phần lặp nhưng nếu CC thiếu thì không có mốc để dựng. P3 bỏ sao chép timing cache giữa câu giống chữ là một bảo vệ khác, không xóa câu và không giải quyết lặp cấu trúc.
3. **Speedup:** `apply_worker_none_fallbacks` chỉ ước lượng tỷ lệ theo thời lượng khi `is_reference_fallback`, map identity, `LinearTempoShift`, có duration tham chiếu hợp lệ và không bị provider hint/guard ưu tiên trước. Hybrid đã ở miền video thì rate 1x đúng thiết kế; provider có đúng phiên bản tăng tốc cũng không cần nhân lần nữa. Không coi browser playback rate là lyric rate. Chưa xác định điều kiện nào xảy ra ở ca 1.
4. **DSP:** `state/mod.rs` badge đang lắng nghe khi capture listening nhưng chưa có lock/tiến độ học đủ điều kiện để hiển thị trạng thái cao hơn; LRCLIB badge chỉ chỉ nguồn, không xác nhận map hay timing từng từ. `evaluate_audio_dsp_decision` CC trực tiếp, live, chỉnh tay hoặc CC đã xác minh nhưng không eligible cho học chỉ lấy ProsodyOnly nếu bật. Không kết luận DSP hỏng từ badge. Cần mode, capture, lock, source, số câu đủ điều kiện/học và config.
5. **Prosody:** `renderer/kinetic.rs::apply_word_prosody` giới hạn phần tăng scale stress 14%, speech energy 3%, onset pulse 2%, glow 22%, scale tổng 1.56; stress/pitch latch chỉ trong cửa sổ đầu từ (effective time trừ start <= 0.42s và hit_age < 0.22s). Đây là ứng viên nguyên nhân hình ảnh chưa rõ, không chứng minh mức stress tracker thực. Tách timing kích hoạt, tín hiệu stress và ánh xạ renderer; không tăng tốc timeline để làm chữ nhấn mạnh.
6. **Provider:** `lyrics.rs::run_provider_race` tìm trong catalog AMLL/LRCLIB/NetEase/QQMusic/Kugou, có bộ chấm ứng viên, nhánh reference variant, rồi LRCLIB plainLyrics; chương trình không đồng nghĩa với tìm trong mọi trang lời bài hát. CC Auto badge của hai ca rap xác nhận nguồn đang hiển thị là CC, không chứng minh lỗi chọn nguồn cụ thể hay kết quả provider. Cần trạng thái enabled, kết quả/score/reason/cache và nhận diện nghệ sĩ để phân biệt không tìm thấy, từ chối, timeout hoặc ghi đè. Không thêm scraping / nguồn không được phép; có thể kiểm tra bằng dữ liệu giả và lời do người dùng cung cấp hợp lệ.

## Đối chiếu hai báo cáo Gemini do người dùng cung cấp

- *Đồng Bộ Nhịp Lời Realtime.docx*: báo cáo đề xuất cải thiện nội suy riêng Việt/Anh/CJK, DP cửa sổ đàn hồi, phạt bỏ đỉnh, lọc transient bộ gõ từ phổ đã có; B chỉ chạy thử 5 Hz, không chỉnh từ đã xuất hiện, giữ biên và abstain. Các ngưỡng đề xuất chưa được kiểm chứng thực nghiệm của dự án; không áp đồng loạt. P3 fixture cũ đã có P90 xấu đi trên nhóm đổi nhịp, nên phải test từng thay đổi riêng.
- *Kiến Trúc Adaptive Lyrics Alignment.docx*: báo cáo đề xuất robust fit, NCC đa tỷ lệ khi thiếu CC, khớp khối cục bộ cho occurrence lặp/đảo, provenance timing theo câu. Phù hợp lỗi phân tầng vừa thấy; không lấy bài báo hay đề xuất làm bằng chứng hiệu quả trên video thật. Ưu tiên sửa độ phủ và khóa nguồn trước; giữ affine khi đủ, chỉ khớp lặp cục bộ khi có chứng cứ, chưa thêm NCC đa tỉ lệ hay model.

## Trình tự đề xuất cho lượt triển khai tiếp theo

- [ ] R1 — Phân biệt độ phủ online/CC/đầu ra, kiểm tra lý do chọn candidate; tạo fixture timed đủ câu + CC thưa, CC sai chữ, CC có đoạn nhạc dạo, plain không mốc. Không nhập nhằng 'không có CC' với 'không có vocal'. Từ chối thay timeline timed hoàn chỉnh nếu bằng chứng Hybrid không bù được mất độ phủ; khi map/neo đủ tin cậy giữ câu online và thời gian nguồn đã hiệu chỉnh. Không ép chèn vào khoảng không có mốc đáng tin, nhất là plain; giữ trạng thái không xác minh riêng. Chọn ngưỡng qua fixture và retest các ca cắt/MV/drop/chapter.
- [ ] R2 — Ưu tiên chữ online đúng bài khi tìm được nguồn được phép, dùng CC làm neo timing (chỉ nhận thay thế khối chữ khi đủ match); tăng khả năng quan sát lỗi tra cứu, không nới bừa bộ lọc title/artist/duration. Thử nghệ sĩ nhiều tên, reup, alias, provider thất bại, cache miss, CC đến trước/sau. Không ép gán timestamp từng từ CC sai chữ cho câu đã sửa khi ánh xạ không chắc.
- [ ] R3 — Speedup và lặp: kiểm map identity/affine và tỷ lệ thời lượng tham chiếu; fixture tăng 1.25x, bản speedup đúng phiên bản, CC identity, outro/intro thêm; tránh double warp. Khi lặp thêm có bằng chứng CC, thử khớp khối kèm context hai bên, kết xuất occurrence riêng trong miền video, không sửa map đơn điệu để nhảy lùi. Không hứa tái tạo lặp nếu không có bằng chứng vị trí.
- [ ] R4 — Prosody trên speech CC và music LRC: đo stress/onset/vocal confidence theo thời điểm đã xác minh, thử A/B gain có giới hạn theo renderer (nhịp và timeline giữ nguyên), kiểm false accents do beat, sustain, speech. Nếu tín hiệu tốt nhưng visual yếu mới sửa renderer; nếu tín hiệu yếu sửa tracker trước.
- [ ] R5 — Tiếp tục P3 tầng A trên câu được xác minh, thử từng thay đổi DP/trọng số và provenance; đo median/P90, độ phủ, lỗi xấu đi. Chỉ thử B nếu A chưa đủ, không mở model hoặc dependency lúc này.

## Kiểm thử và trạng thái

- Đã chạy lại 4 test lọc `hybrid`, 1 `test_plain_lyrics_forced_alignment_with_word_offsets`, 1 `untrusted_repeats_keep_video_order_and_export_once`; 6/6 pass. Test plain cố ý bỏ câu thiếu mốc và test lặp giữ fallback đúng video order, vì vậy không phủ yêu cầu giữ timeline timed đầy đủ khi CC thưa hoặc tái sử dụng một khối nguồn ở occurrence sau. Chưa chạy lại toàn bộ suite/release do không sửa source.
- Thủ công: 6 ca của người dùng là bằng chứng triệu chứng (không đủ để nghiệm thu), chưa có 10 mốc/bài, replay/seek/CC toggle, hash app hoặc benchmark tài nguyên. Chưa sửa runtime, chưa xác nhận các ca đã được giải quyết.
- Lần retest: giữ cùng video, cấu hình, vị trí và bản build. So CC ON/OFF trên ca 1–2/5–6 với thời điểm có vocal nhưng thiếu CC; chụp trạng thái trước/sau. Ca 3–4: so Audio DSP on + Prosody ON/OFF, chọn 3 đoạn nhanh/chậm/nhấn của mỗi video; ghi độ trễ/độ đậm riêng. Nếu còn lỗi gửi phần chẩn đoán đã lược bỏ log/nội dung: nhận diện, nguồn, ứng viên, sync/map/rate/anchor, CC ref, Audio DSP và trạng thái. Không cần gửi âm thanh hoặc lời bài hát.

## Triển khai tiếp theo (2027-01-01)

Baseline vẫn `c6ba916`, working tree chứa phần bảo vệ P3 trước đó. Không thay renderer, provider ranking hoặc thuật toán DP nội câu trong lượt này.

- R1: test đỏ `sparse_cc_cannot_replace_full_timed_lyrics` (32 câu nguồn / 6 cue có lệch phi tuyến). Giữ đường map Verified trước, sau đó từ chối Hybrid thay thế timed source nếu số bubble đầu ra dưới 75% số bubble nguồn. Đây là ngưỡng bảo thủ khởi điểm, không phải phép đo coverage chính xác. Dùng từ/bubble thay vì số cue để bớt nhạy với việc chia/gộp cue. Log số bubble và câu nguồn/đầu ra, nhãn Hybrid thêm số câu gốc. Plain vẫn nhận CC một phần khi đủ khớp; không nội suy câu không có mốc. Cân nhắc ghép câu vào vùng thiếu CC bằng neo cục bộ nhưng hoãn: khi map không được xác minh, nội suy toàn khoảng có thể làm lời chạy qua thoại/drop. Giới hạn: thiếu ít hơn ngưỡng hoặc CC có nhiều chữ sai vẫn có thể mất câu; chưa phải bảo toàn mọi câu.
- R2: thêm chẩn đoán kết quả từng lượt provider (network_ok, số item LRCLIB hoặc score/title/artist/ref/plain nếu có), số job chưa xong, cache hit và kết quả chọn. Không ghi query/lời/audio trong log chẩn đoán mới. Không nới ngưỡng chọn provider và không thêm provider mới vì chưa có dữ liệu xác minh hai ca rap. Cần test lại để tìm điều kiện không có ứng viên; không suy rằng `network_ok=true` là có lời phù hợp. Các log chỉ là aggregate mới, không lưu nguyên bản vào docs.
- R3: test đỏ `explicit_reference_speedup_is_not_overridden_by_studio_offset_hint`: reference 240s / media 192s, hint offset giữa provider đã ngăn rate 1.25x. Chỉ ưu tiên tỷ lệ thời lượng nếu đúng reference fallback và LinearTempoShift có ratio hợp lệ; không áp thêm vào map CC/DSP, không cộng offset studio. Map không identity đã có không bị ép thay. Test đỏ `hybrid_recovers_extra_exact_repeated_block_with_online_text` và `extra_confirmed_block_prevents_identity_map_from_hiding_tail_occurrence`. Dùng cửa sổ 3 câu distinctive consecutive khớp chính xác 3 cue đầy đủ ở ít nhất hai occurrence riêng biệt, duy nhất về vị trí source block. Không nới DP toàn cục hay cho map nhảy lùi. Nếu có bằng chứng repeat, map đơn điệu không được xác nhận là đủ; Hybrid tạo timeline video và lặp secondary hợp lệ từ source theo occurrence. Không thay timestamp vùng đã xác nhận xung đột, không cache timing chung cho câu lặp. Không khôi phục repeat khi CC thiếu, sai chữ nhiều hoặc khối mơ hồ; vẫn ưu tiên an toàn.
- R4/R5: chưa triển khai, chờ xác định nguồn và nhịp cấp câu từ test thực tế. Không mở B/model mới hoặc gain renderer khi chưa có đối chứng.

- Bổ sung trước build cuối: đổi khóa CC cache thành `cc2|r1|...` (giữ cấu trúc lưu bounded v2) tại enqueue và apply, để map cũ không bỏ qua kiểm tra repeat/coverage. Không xóa cache/mốc chỉnh tay; cache cũ không được đọc bằng key mới. Test `new_alignment_cache_identity_does_not_reuse_pre_repeat_maps`; đã dừng build release trung gian chủ động trước khi chạy lại full test/Clippy/release cho source cuối.

**Kết quả release cuối:** `cargo build --release --locked --offline --manifest-path native/Cargo.toml` pass (3 phút 23 giây). File `native/target/release/float-lyric.exe`, 2.408.448 byte (+14.336 byte so với bản P3 trước 2.394.112), SHA256 `57D9D0C6C6972DC26DADF3385D84028C31A47FB4C6879D87982269E2998146FB`; HEAD `c6ba916`, working tree chưa commit. `git diff --check` pass (cảnh báo LF/CRLF), 154 link nội bộ không hỏng. Không chạy app, không xóa cache, chưa đo hiệu năng/nhịp thật; người dùng thử bản release mới. Kết quả build trung gian đã dừng không dùng để nghiệm thu.

## Retest thực tế lần 2 (2027-01-02)

HEAD `c6ba916`, working tree chứa P3 và R1–R3 trước đó. Nguồn: phản hồi và ảnh người dùng; không thu âm, không truy vấn lời thật. Cool Kids được người dùng xác nhận ổn về cảm nhận (chưa đo sai số). Các ca chưa đạt:

| Video ID | Quan sát | Phân loại |
|---|---|---|
| `F7XrheGFiVY` | Wannabe, speed up 1 giờ; video dài 1:02:07, tại 27:42 mất lời, rate 1x | Chu kỳ lặp chưa rõ; source gốc chỉ một lần; không thể lấy tổng thời lượng video làm mẫu số tính tempo. |
| `CwZg9mWKkNY`, `syt0aVSEL7E` | Rap Chậm Thôi, Breakfast vẫn dùng CC tự động và sai chữ | Chưa có ứng viên online phù hợp được chọn. Log tổng hợp nhiều lượt có search LRCLIB trả item nhưng không có winner, một số provider lỗi mạng; không gán log xen kẽ cho bài riêng. |
| `d1BB1tFn-5g` | Salt (Syn Cole Remix), NetEase YRC, DSP khóa +6.86s ở 0:35 nhưng hiển thị khác đoạn video | Có thể lệch timeline/false lock hoặc sai phiên bản nguồn. Chưa có đối chứng DSP OFF; không kết luận chỉ từ ảnh. |
| `93uBj2Ppko4` | Payphone Vicetone Remix bị nhận diện thành Supreme Cuts Remix | Xung đột tên phiên bản, không phải lỗi nhấn nhá. |
| `72hp9Bqfpz4` | Cry For Me – Michita ft. Ami bị nhận thành Ozora Crystal – MiChita; CC Auto en chỉ có nhãn nhạc ở thời điểm ảnh | Xung đột danh tính Content ID; tiêu đề Latin không chứng minh ngôn ngữ hát. |

### R2b — vá trực tiếp, không mở rộng model

- Tách tên remixer từ ngoặc hoặc hậu tố `|`, giữ trong query, signature và catalog; catalog chỉ nhận đúng named edit; provider loại bản remix có tên xung đột/không rõ, vẫn cho phép bản gốc làm reference (không đảm bảo edit khác sẽ đồng bộ). Không thêm nguồn, không suy luận ID riêng từng video. Đổi cache lookup `v3|r2|` và catalog `cat_v2|`, không xóa cache cũ hoặc override; lượt đầu có thể tra lại kể cả bài từng đúng. Guard ở đầu ra provider chưa đảm bảo provider nội bộ tìm được ứng viên tốt thứ hai nếu nó đã loại bỏ trước đó.
- Khi title/artist rõ bằng dấu phân cách và artist khớp mạnh, nhưng title Content ID khác rõ trong cùng họ script, chọn cặp title/artist; manual override vẫn ưu tiên, khác script không phải bằng chứng xung đột. Thử catalog lại khi Content ID bị bác bỏ. Không bảo đảm mọi alias được nhận diện. Nếu ISO chưa rõ và song/artist rất mạnh, giảm phạt khác script Latin; giữ phạt ISO đã biết và nhãn bản dịch không yêu cầu.
- LRCLIB plain fallback chỉ rank ứng viên có plain body thật; dùng plain body để chấm, không cộng bonus synced. Đây là sửa logic đã thấy trong mã, chưa chứng minh hai bài rap có nguồn plain hợp lệ. Nếu API không trả lời đúng hoặc CC khớp quá thấp, vẫn không thể sửa chính tả tự tin.
- Negative cache của provider race chỉ ghi khi có phản hồi thành công và mọi job thực sự hoàn tất thành công; lỗi, timeout hoặc hủy job không là definitive miss. Không đổi thời hạn hay thêm retry nền. Catalog cache đổi namespace nhưng không thay policy network ở lượt này.
- Test tự động: 4 regression mới (xung đột Content ID, named remix/catalog/cache, ranking plain, Latin-title/vocal-language); suite 220/220. Test nhận diện dùng metadata, text fixture tự tạo, không dùng lời thật.

### Tiếp theo — R3b/R4 (chưa làm)

- Bản lặp dài: so sánh cách xác định period/phase từ đặc trưng audio cục bộ hoặc CC/mốc người dùng; cần tối thiểu hai occurrence có chứng cứ, xác minh ổn định khi seek/restart. Không modulo thời lượng bản studio, không đổi tốc độ phát YouTube; rate lyric nội bộ mới là thứ cần căn. Cần tách map một chu kỳ với timeline toàn video; bản intro/outro khác hoặc có nhiều bài không được giả định lặp. Ngưỡng và tải tài nguyên cần fixture riêng.
- Salt: thử đúng đoạn với offset reset và Audio DSP OFF/ON, ghi nguồn, rate, offset, loại lock; nếu lời đúng nhưng sai thời điểm, đối chiếu DSP lock theo nhiều cửa sổ không đổi ngưỡng mù. Nếu lời khác bản, ưu tiên phiên bản/CC. Prosody R4 vẫn đợi test A/B sau khi xác minh source và line timing.
- Liên kết: [plan P2.5](../plans/2027-01-01-project2.5-adaptive-alignment.md), [ADR](../decisions/2027-01-01-hybrid-cc-alignment.md), [spec](../specs/2027-01-01-project2.5-adaptive-alignment-design.md), [report P2.5](../reports/2027-01-01-project2.5-verification.md), [plan P3](../plans/2027-01-01-project3-adaptive-pacing.md), [report P3](../reports/2027-01-01-project3-verification.md).

- [Prompt Deep Research follow-up](../research/2027-01-02-field-test-followup-research-prompts.md) cho period/phase, lyrics retrieval/CC và false lock/prosody; chưa nhận kết quả nghiên cứu.

**Kiểm chứng build R2b:** suite 220/220, Clippy pass, release pass (1m54s). File `native/target/release/float-lyric.exe`, 2.413.056 byte, SHA256 `1BCE80EC88919B8D9306BBD913F2D1588D6D9812673B554AFFD726B12384F2B1`. HEAD `c6ba916`, working tree chưa commit, không chạy app hoặc xóa cache. [Report P2.5](../reports/2027-01-01-project2.5-verification.md) · [report P3](../reports/2027-01-01-project3-verification.md). Nghiệm thu thủ công vẫn mở.

- 2027-01-02: ghi nhận [quyết định phối hợp Hybrid CC–DSP](../decisions/2027-01-01-adaptive-pacing-scope.md) cho P3: Hybrid ưu tiên nội dung và mốc xác minh, DSP đề xuất nhịp nội suy khi đủ tin cậy; xung đột lớn không cưỡng ép đồng bộ. Chưa triển khai; [plan P3](../plans/2027-01-01-project3-adaptive-pacing.md) và [report](../reports/2027-01-01-project3-verification.md) giữ trạng thái chưa hoàn tất.

- [Đối chiếu sau v0.6.0 và kế hoạch sửa lỗi trước khi nghiệm thu P3](../plans/2027-01-02-stabilization.md).

### Theo dõi R3b — 02/01/2027

[Task 2.4](../reports/2027-01-02-stabilization-task-2.4.md) đã triển khai đo phase/period từ các cụm CC quan sát được, phục hồi occurrence theo timeline video, kiểm loop 8 chu kỳ và restart mô phỏng. Chưa nghiệm thu seek/restart thực tế, audio-only hoặc hiệu năng trên video dài; không suy từ duration. R4 và các ca đo nghe thực tế vẫn mở.
