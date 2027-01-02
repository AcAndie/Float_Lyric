# Project 3 — Adaptive Pacing (DSP-first)

2027-01-01 · Phạm vi thay thế Tier 2 model theo phản hồi người dùng. Đã nghiên cứu mã; chưa sửa mã chạy. Mốc baseline `c6ba916`. [Mục lục](../../README.md) · [Thiết kế](../specs/2027-01-01-project3-adaptive-pacing-design.md) · [Điều tra](../investigations/2027-01-01-adaptive-pacing-audit.md) · [Quyết định](../decisions/2027-01-01-adaptive-pacing-scope.md) · [Preflight cũ](2027-01-01-project3-preflight.md) · [Plan 2.5](2027-01-01-project2.5-adaptive-alignment.md) · [Nghiên cứu](../research/2027-01-01-project3-related-projects.md).

## Kết quả cần đạt

Khi một câu chuyển từ hát nhanh sang ngân dài, người xem theo kịp phần nhanh và vẫn thấy từ đang ngân được nhấn đúng lúc. Câu sau bắt đầu theo mốc đã xác minh. Nếu tín hiệu không rõ, lịch hiện tại tiếp tục chạy đều. Dùng trải nghiệm phụ đề YouTube làm tham chiếu cảm nhận. Các ngưỡng dưới đây là đề xuất riêng của dự án, chưa đo trên bài thật.

**Phạm vi tối thiểu** gồm đo chất lượng, sửa xung đột đã tái hiện và tận dụng lịch từ hiện có. Mỗi lần mở rộng phải giải quyết một lỗi còn thấy khi nghe. Không thêm model, dependency, capture, đồng hồ, giao diện cấu hình hoặc renderer mới. Giữ nguyên provider, nội dung, bản dịch và thứ tự từ.

## Tiến độ và đường triển khai

- [x] P0 — Điều tra mã tại `c6ba916`, lập kế hoạch và xác định tiêu chí kiểm tra. Lần chạy ở P0 đạt 205/205 Rust test.
- [ ] P1 — Đo đối chứng, tách lỗi chọn câu khỏi lỗi nhịp trong câu.
- [ ] P2 — Tái hiện và sửa lỗi ảnh hưởng tới quyền cập nhật, khôi phục và cache.
- [ ] P3 — Tầng A. Cải thiện lịch nội suy và dùng lại kết quả học đúng câu nếu P1 cho thấy cần.
- [ ] P4 — Tầng B tùy chọn. Thử điều chỉnh ngay lần đầu nếu tầng A còn hụt nhịp.
- [ ] P5 — Nghiệm thu phiên bản đơn giản nhất đạt yêu cầu, ghi kết quả và cách quay lại.

P1 và việc viết test P2 có thể tiến hành song song. Khi thiếu mẫu nghe, tiếp tục kiểm tra tự động và ghi rõ phần chưa đo. Nếu P1 đã đạt mục tiêu, hoàn tất các sửa lỗi cần thiết ở P2 rồi sang P5. Nếu A đạt thì bỏ qua B. Ghi lý do bỏ qua trong nhật ký, không đánh dấu một thử nghiệm chưa chạy là đã đạt.

## Phân quyền cập nhật

| Trường hợp | Xử lý trong Project 3 |
|---|---|
| File người dùng, map chỉnh tay, timestamp từ gốc, CC có offset thật | Giữ nguyên kể cả khi cache có dữ liệu |
| LRC thường với map đã xác minh hoặc DSP đã khóa | Cho phép học trong biên câu. Giữ cơ chế căn tổng thể hiện tại |
| Hybrid online có câu khớp chắc và toàn bộ thời gian từ do nội suy | Cho phép theo từng câu, dùng `WordLearnOnly` khi cần học. Giữ map identity theo video |
| Hybrid có offset một phần, nguồn mơ hồ hoặc chỉ biết nhãn Fallback | Bỏ qua cả câu. Giữ câu có mốc thật làm đối chứng |
| CC trực tiếp, live DOM, plain chưa được nâng cấp, showcase | Giữ đường xử lý hiện có. Không áp lịch P3 |
| Chưa khóa, đang hold, cảnh báo drift hoặc mất tín hiệu | Ngừng đề xuất mới. Drift hủy lịch P3 không còn đáng tin |
| Audio DSP tắt | Dừng P3, khôi phục lịch của nguồn hiện hành, giữ căn CC và chỉnh tay |
| Prosody tắt | Bỏ hiệu ứng nhấn. Giữ timing hợp lệ và quyền học độc lập với hiệu ứng |

`MediaClock` và `effective_lyric_time` tiếp tục quyết định vị trí phát. P2.5 quyết định map và câu. P3 chỉ điều chỉnh mốc từ đủ điều kiện. Prosody cung cấp năng lượng, trọng âm và cao độ. Kinetic tự tính tốc độ chuyển động từ lịch từ. Karaoke dùng cùng lịch cho con trỏ. Scroll giữ mốc chuyển câu.

## P1 · Đo đối chứng

- [ ] **1.1** Ghi HEAD, bản build, cấu hình, máy, chế độ hiển thị, tốc độ phát, nguồn timing và tình trạng cache. Dùng thư mục cache thử nghiệm riêng. Không xóa cache thật. Đối chiếu [báo cáo 2.5](../reports/2027-01-01-project2.5-verification.md) và [preflight](../reports/2027-01-01-project3-preflight.md).
- [ ] **1.2** Hoàn thành phần nghe còn lại của 2.5 trên hai video đã ghi trong plan 2.5 khi người dùng mở nguồn. Chọn ít nhất 10 mốc độc lập mỗi bài, kiểm cả ba chế độ, seek, pause, remix và chapter. Nếu lệch cả câu hoặc sai phiên bản, ghi lỗi 2.5 riêng và loại đoạn đó khỏi phép đo nhịp từ cho đến khi chọn đúng câu.
- [ ] **1.3** Chuẩn bị mẫu tổng hợp có mốc biết trước và đoạn nghe được phép sử dụng. Phủ nhanh → chậm, chậm → nhanh, đều, ngân dài, trống mạnh, nhạc dạo và điệp khúc đổi cách hát. Ưu tiên tiếng Việt, thêm Anh và CJK để kiểm tra trọng số. Ghi rõ nhóm thiếu mẫu.
- [ ] **1.4** Chạy cùng đoạn hai lượt, lần đầu cache trống và phát lại sau khi học. Chấm mốc nghe trước khi xem kết quả chương trình. Dùng thời điểm từ được kích hoạt để đo, tránh nhầm lúc Kinetic đưa từ vào vùng xem trước. Ghi riêng thời điểm kết thúc phần ngân và chuyển câu.

**Đầu ra** là bảng đối chứng theo mẫu P5. Xác định nguyên nhân chính cho từng đoạn, gồm sai câu, chia thời gian sai, hiệu ứng nhấn sai hoặc chuyển động giật. Nếu chỉ hiệu ứng sai, kiểm tra Prosody và renderer trước khi thay thuật toán timing.

## P2 · Bảo vệ dữ liệu và vòng đời

Viết test tái hiện trước mỗi sửa đổi. Khi test cho thấy hành vi hiện có đã đúng, giữ nguyên mã và lưu test nếu nó bổ sung phạm vi kiểm tra.

| Việc | Điểm vào trong `native/src/` | Điều kiện hoàn thành |
|---|---|---|
| 2.1 Giới hạn ghi | `lrc.rs` · `apply_line_relative_word_timings` | Thử câu đầu, giữa, cuối và hai câu sát nhau. Kiểm toàn bộ trước khi ghi. Từ ngoài câu giữ nguyên cả start/end. Từ trong câu có thời lượng dương, đúng thứ tự, không vượt biên. Dữ liệu hỏng bị từ chối toàn bộ |
| 2.2 Khôi phục | `state/events.rs`, `state/types.rs`, `state/mod.rs`, `state/menu_actions.rs` | Học → drift → CC đánh giá lại thất bại → Audio OFF vẫn khôi phục đúng lịch nguồn. Thử cả cache hit, tắt CC, đổi nguồn và xóa cache. Không khôi phục LRC cũ đè Hybrid mới |
| 2.3 Cache | `state/mod.rs`, `dsp_sync.rs` | Tái hiện tạo khóa → DSP lock → flush → mở lại. Cùng timeline hợp lệ phải đọc được. Đổi video, nội dung, biên câu hoặc nguồn không dùng kết quả cũ. Kiểm tra thay đổi map trước khi quyết định sửa khóa |
| 2.4 Điệp khúc | `propagate_learned_line_to_lyrics`, `apply_dsp_word_cache_entry` | Hai câu chữ giống và độ dài gần nhau nhưng nhịp khác. Cả lúc phát lẫn khi đọc cache đều giữ mốc nguồn và kết quả học riêng của câu đích. Không tính bản sao là câu đã học |
| 2.5 Sự kiện cũ | `audio_capture.rs`, `state/events.rs`, `state/alignment.rs` | Giả lập kết quả tới trễ sau seek cùng track, đổi chapter, CC đến muộn hoặc đổi candidate. Bỏ kết quả cũ trước khi ghi. Chỉ thêm mã phiên seek nếu generation hiện có chưa đủ |

- [ ] 2.1 và 2.2 đạt trên LRC và Hybrid giả lập. Lưu tối thiểu timing gốc cần khôi phục theo câu đã đổi, gắn với đúng timeline.
- [ ] 2.3 và 2.4 đạt cho lần học và phát lại. Nếu đổi ý nghĩa dữ liệu, tăng phiên bản cache từ v2 và bỏ qua bản không tương thích. Không lưu bản lời, transcript CC hoặc âm thanh vào cache mới.
- [ ] 2.5 đạt với sự kiện đến sai thứ tự. Chạy lại bộ test hiện hành, ghi lỗi nào đã tái hiện và lỗi nào chỉ là nghi vấn.

## P3 · Tầng A, tận dụng lịch và bộ học hiện có

- [ ] **3.1 · Lần phát đầu.** Trong `lrc.rs` và `dsp_sync.rs`, so lịch chia theo ký tự hiện tại với trọng số âm tiết và dấu ngắt đã có trong learner. Chỉ thay cách chia ở câu nội suy nếu đo tốt hơn. Kiểm tra giới hạn vocal span với câu ngân dài. Nếu biên câu bị cắt sớm, ghi riêng lỗi biên, không dồn từ để bù.
- [ ] **3.2 · Quyền theo câu.** Trong `align.rs`, xác định khi dựng Hybrid liệu câu khớp có toàn bộ timing từ do nội suy hay không. Truyền một cờ theo câu qua `state/alignment.rs`. Không suy từ nhãn `Fallback`. Cờ thiếu, sai độ dài hoặc không rõ nguồn phải dẫn tới bỏ qua. Giữ guard cho CC trực tiếp và live.
- [ ] **3.3 · Worker.** Dùng cùng điều kiện cho chọn mode, đếm câu, tạo `words_per_line`, nhận event và đọc cache. Có thể truyền danh sách từ trống cho câu bị khóa để giữ đúng chỉ số. Tận dụng giới hạn 2–32 từ của learner. Với Hybrid đủ điều kiện, kiểm tra `WordLearnOnly` không phát lock, hold hoặc drop anchor. Nếu không còn câu cần học, quay về ProsodyOnly hoặc dừng theo cấu hình.
- [ ] **3.4 · Phát lại.** Giữ DP sau câu, kiểm confidence và áp kết quả đúng câu khi phát lại ở biên an toàn. Không thay đổi từ đã hát trên màn hình. Đếm hoàn thành theo số câu đủ điều kiện. Bỏ truyền mẫu điệp khúc sang Hybrid trong bản đầu. Kiểm tra xuất LRC không biến lịch thử thành mốc vĩnh viễn hoặc áp map hai lần.
- [ ] **3.5 · So sánh.** Chạy lại P1 với cùng mốc. Tách lợi ích của chia trọng số ở lượt đầu khỏi lợi ích của DP/cache ở lượt sau. Nếu sai số còn lại tập trung ở đầu câu trước khi đủ tín hiệu, ghi giới hạn này khi quyết định có thử B.

## P4 · Tầng B tùy chọn, điều tiết trong lần nghe đầu

**Chỉ thử khi** P1 và P3 cho thấy đoạn đổi nhịp giữa câu vẫn sai rõ ở lượt đầu dù biên câu đúng. Dùng tùy chọn thử nghiệm nội bộ mặc định tắt. So sánh A+B với A trên cùng đầu vào, không dùng dữ liệu tương lai để dự báo.

- [ ] **4.1** Trong worker hiện tại, dùng `VocalFrame`, xác suất vocal và đỉnh onset đã lọc. Thử cửa sổ 0,8 giây, cập nhật tối đa 5 lần/giây. So mật độ onset gần đây với mật độ âm tiết dự kiến cùng khoảng thời gian. Chỉ chỉnh khi nhiều quan sát liên tiếp đồng thuận. Một đỉnh đơn lẻ, thiếu đỉnh hoặc thay đổi âm lượng chưa đủ để kết luận đổi nhịp.
- [ ] **4.2** Khi nhanh, rút ngắn khoảng cách vài từ sắp tới. Khi chậm có bằng chứng, giãn khoảng cách. Giảm dần điều chỉnh về cuối câu để trở lại mốc cố định. Không nhân cùng hệ số cho toàn bộ phần còn lại rồi chuẩn hóa lại vì hai thao tác sẽ triệt tiêu nhau. Giới hạn ban đầu ±200 ms mỗi onset so với lịch gốc, không cộng dồn. Nếu không đủ khoảng trống, bỏ đề xuất.
- [ ] **4.3** Chỉ giữ đề xuất mới nhất của câu. State kiểm lại phiên, timeline, câu, quyền sửa và thời gian hiện tại. Giữ nguyên từ đang hát, từ đã qua và phần xem trước có nguy cơ giật. Không thay ID, không chạy DP theo khung hình, không thêm hệ số tốc độ cho Kinetic, không ghi đề xuất tạm vào cache hoặc export.
- [ ] **4.4** Hủy dữ liệu đang chờ khi seek, đổi nguồn, thay map, đổi tốc độ phát, pause, hold, drift, tắt DSP hoặc đổi bài. Khi tín hiệu yếu, giữ lịch an toàn, không tự đóng băng câu. Thử 0,8×, 1×, 1,6× để phát hiện nhân đôi tốc độ.
- [ ] **4.5** Kiểm tra Kinetic không lặp nhấn hoặc giật từ đã xuất hiện, Karaoke không lùi con trỏ, Scroll không đổi câu sớm. Bỏ B nếu lợi ích không rõ, độ trễ làm mất phần có thể chỉnh, hoặc xuất hiện hồi quy.

## P5 · Nghiệm thu và phát hành

### Kiểm tra tự động

Chạy từ thư mục gốc. Sau mỗi nhóm sửa, chạy test liên quan rồi chạy toàn bộ trước khi kết thúc. Dùng dữ liệu tổng hợp, không ghi âm thanh người dùng vào repo.

```powershell
git status --short --branch
git rev-parse --short HEAD
cargo test --locked --manifest-path native/Cargo.toml
cargo clippy --locked --manifest-path native/Cargo.toml --all-targets -- -D warnings
cargo build --release --locked --manifest-path native/Cargo.toml
git diff --check
```

- [ ] Các test cũ và mới đạt. Nếu thay hành vi đã có test, ghi rõ lý do và bổ sung kiểm tra bảo vệ tương đương. Chạy kiểm tra extension theo workflow release khi thay bridge hoặc đóng gói.
- [ ] Kiểm tra dữ liệu rỗng, NaN, timestamp đảo, câu quá ngắn, khoảng thưa, cue hỗn hợp, đỉnh trống và rung giọng. Không ghi sai nguồn, không vượt biên, không kích hoạt hai lần, không tác động câu kế tiếp.
- [ ] Đo bản release trên cùng máy với cùng cấu hình. Ghi kích thước, CPU, GPU, RAM, P95 thời gian xử lý của worker khi phát và mức nghỉ khi ẩn. Kiểm tra không tăng số phiên capture, không phát sinh hàng đợi tăng liên tục.

### Kiểm tra thủ công và quyết định

- [ ] Nghe lại mốc P1 ở Kinetic, Karaoke và Scroll. Thử riêng CC, Audio DSP và Prosody bật/tắt, kéo tua hai chiều, pause/resume, buffering, mute, fullscreen, chuyển tab, đổi bài và khởi động lại. Kiểm tra nhấn lúc giọng mạnh, từ ngân, khoảng im và trống mạnh.
- [ ] Đo sai số tuyệt đối giữa mốc kích hoạt và mốc nghe độc lập trong cùng miền thời gian. Báo median và P90 trên **toàn bộ mốc đủ điều kiện**, kể cả mốc thuật toán bỏ qua. Ghi số mốc không kích hoạt riêng. Coverage bằng số mốc được điều chỉnh chia số mốc đủ điều kiện. Báo số mốc xấu đi, không gộp nhanh và chậm hoặc lần đầu và replay.
- [ ] Tạo `docs/superpowers/reports/2027-01-01-project3-verification.md` khi có phép đo đầu tiên, liên kết hai chiều với plan, spec, điều tra, ADR và mục lục. Dùng bảng dưới cho từng nhóm. Ghi số mẫu nhỏ và phần chưa kiểm tra. Chỉ lưu kết quả tổng hợp.

| Bản / Git | Nhóm / mode / lượt | Số mốc / bỏ lỡ | Median / P90 (ms) | Coverage / xấu đi | Giật, lùi, nhấn sai | Tài nguyên | Kết luận |
|---|---|---|---|---|---|---|---|
| Đối chứng | Chưa đo | — | — | — | — | — | Chờ P1 |
| A | Chưa đo | — | — | — | — | — | Chờ P3 nếu cần |
| A+B | Chưa đo | — | — | — | — | — | Chỉ khi thử B |

**Mốc quyết định đề xuất** cho lần thử đầu là median ≤200 ms và P90 ≤400 ms, nằm trong khoảng của spec. Chốt ngưỡng và ngân sách tài nguyên sau khi đo đối chứng, trước khi so các bản. Giới hạn dịch ±200 ms ở P4 là giới hạn can thiệp, độc lập với sai số đo được.

| Kết quả | Hành động |
|---|---|
| Đối chứng đủ tốt và nghe ổn định | Giữ cách hiện tại cùng các sửa lỗi P2 đã kiểm chứng |
| A cải thiện nhóm mục tiêu, không làm xấu nhóm khác và đạt mốc nghe | Chọn A, bỏ B |
| A+B cải thiện thêm lần đầu, không gây rung, đạt ngân sách | Chọn A+B nếu lợi ích lặp lại trên đoạn chưa dùng chỉnh tham số |
| Sai mốc bảo vệ, lùi từ, ghi nhầm nguồn, mất rollback hoặc tăng tài nguyên vượt ngân sách | Không bật phần gây lỗi. Quay lại bản gần nhất đã đạt và chạy lại ca hỏng |
| Mẫu ít, thiếu nghe thực tế hoặc kết quả chưa rõ | Ghi chưa đủ bằng chứng, giữ mặc định hiện hành |

**Cách quay lại.** Tắt B, hủy đề xuất đang chờ và phục hồi lịch A ở biên an toàn. Nếu A lỗi, tắt đường học mở rộng, trả lại timing gốc của đúng nguồn, bỏ qua cache không tương thích. Giữ cấu hình và chỉnh tay của người dùng. Kiểm tra lại sau khi khởi động lại. Không dùng việc tắt toàn bộ Audio DSP làm cách duy nhất để gỡ P3.

**Hoàn tất** khi đã ghi phiên bản được chọn, lý do bỏ qua các bước tùy chọn, kết quả tự động và thủ công riêng, giới hạn còn lại và mốc Git thực tế. Sau mỗi task cập nhật checklist và nhật ký ngay trong plan với việc đã làm, test, sai khác và bước tiếp. Nếu bị gián đoạn, kiểm tra Git rồi tiếp tục từ ô chưa xong đầu tiên.

## Nhật ký

- Kiểm tra bản kế hoạch hoàn chỉnh ngày 2027-01-01 đạt 116/116 liên kết Markdown nội bộ và `git diff --check`. Đã kiểm tra riêng khoảng trắng cuối dòng và ký tự lỗi trong plan chưa được Git theo dõi.

- 2027-01-01 · Hoàn thiện plan tại `c6ba916`. Bổ sung P1–P5, điều kiện bỏ qua, ma trận quyền sửa, đối chứng, tiêu chí phát hành và khôi phục. Các thông số thử chưa được đo. Chỉ sửa tài liệu, không chạy lại test Rust. Bước tiếp theo là P1 và test tái hiện P2.

- P0 — `c6ba916`. Đọc cả clock, parse/align, state arbitrage/modes, WASAPI worker, learner/cache, renderer; xác nhận nền đã có weighted word durations, DP hậu nghiệm, cadence Kinetic, stress pitch atomic. Tìm guard cả bài chặn Hybrid, provenance mixed, writer có thể chạm hàng xóm, drift reset cờ, cache key có map động, chorus và seek cần kiểm chứng. Đã chuyển scope và viết [audit](../investigations/2027-01-01-adaptive-pacing-audit.md), [spec](../specs/2027-01-01-project3-adaptive-pacing-design.md), [ADR](../decisions/2027-01-01-adaptive-pacing-scope.md). `cargo test --locked --offline --manifest-path native/Cargo.toml` đạt 205/205. Tự động khác lấy từ preflight, không chạy lại; chưa nghiệm thu thủ công, chưa tạo fixture riêng để tái hiện rủi ro. Chưa sửa production code; chưa chọn ngưỡng cuối/có bật B hay không. Bước tiếp theo P1, không nhảy thẳng vào model hoặc P4.
- Kiểm tra tài liệu P0: 112 link Markdown nội bộ (gồm file URI cũ), không link hỏng; `git diff --check` đạt, kiểm trailing whitespace và ký tự thay thế UTF-8 ở 7 tài liệu chưa track đạt. Git cảnh báo chuyển LF/CRLF theo cấu hình, không có diff native/extension. Chưa commit.

- P1 (tự động, 2027-01-01, HEAD c6ba916, working tree ban đầu chỉ có docs): chạy lại 205/205 test offline; Cargo package 0.5.0, Windows, baseline release có sẵn 2.394.112 byte (không xác nhận bản build đó thuộc HEAD). Không đọc được CIM cấu hình máy. Fixture VocalFrame 50 Hz độc lập, 5 mốc mỗi nhóm, không dùng audio/cache thật: nhanh→chậm median/P90 lần đầu 496/992 ms, DP candidate 484/1024 ms; chậm→nhanh 324/668 và 276/976 ms; đều 72/144 và 36/36 ms. Đây là số tổng hợp trước khi sửa timing, không phải kết quả replay UI; DP có thể làm xấu đuôi phân bố, nên không kết luận có thể mở rộng mặc định. 1.1/1.3/1.4 hoàn thành một phần; chưa có mẫu nghe và metadata máy đầy đủ, 1.2 chờ nguồn người dùng. Tiếp tục P2 bằng test tái hiện; giữ P3/B có điều kiện.

- P2.1 (đã kiểm chứng tự động): test mới writer chạy đỏ trên HEAD, do mốc cuối vượt line.end_time. Writer mới fail closed nếu biên hoặc hàng xóm không phù hợp, không co end của câu trước, chỉ dung sai lượng tử hóa cache dưới 1 ms. Test đầu/giữa/cuối và các ca invalid cũ đạt; fixture cache cũ dùng end 2000 ms cho câu thật 1840 ms được chỉnh thành mốc hợp lệ.
- P2.2/2.3/2.4 (triển khai nền an toàn, chưa nghiệm thu thủ công): lưu start/end/emphasis gốc của các từ thuộc câu đã thử ghi, không parse lại candidate; reset cache/drift/toggle/manual/source trả về lịch nguồn. Tách identity v3 theo line bounds, candidate, CC key và map; offset AudioDsp tự sinh không đổi identity tương đối lúc cold lock. Map CC/provider giữ phân biệt. Writer và cache chỉ áp dụng exact line; bỏ sao chép chorus cả lúc nghe và phát lại, không lưu template chữ mới. Cache v2 bỏ qua, không xóa thư mục cache thật. Giữ export exact đã học khi người dùng chủ động lưu override; không có proposal tạm B để xuất. Test snapshot, identity, và test regression chorus/cache đã cập nhật đạt; chưa chạy full vòng đời AppState thật với Hybrid hoặc CC thất bại.
- P2.5: thêm seek epoch cho LineWordsLearned để reject kết quả cũ trong cùng generation, đồng thời xử lý sự kiện nguồn/seek trước DSP. Giữ nguyên clock, capture và các mode. Chưa xác minh thủ công seek/late CC; các test generation sẵn có vẫn đạt.
- P3/P4: fixture P1 cho thấy DP cải thiện median nhưng có thể giảm chất lượng P90 ở hai nhóm đổi nhịp. Chưa đủ bằng chứng mở quyền Hybrid cue-only hoặc đổi phân phối LRC, nên chỉ hoàn thiện phần bảo vệ A đang có (exact replay, scope, rollback). Giữ guard Hybrid cả bài và không triển khai B lúc này. Không coi việc bỏ qua là thí nghiệm đã đạt. Bước tiếp theo: nghe sample do người dùng cung cấp và chọn phương án theo P5.

Cập nhật triển khai (2027-01-01): xem [báo cáo kiểm chứng Project 3](../reports/2027-01-01-project3-verification.md) để phân biệt phần đã sửa/test tự động với phần nghiệm thu còn thiếu.

### Checklist thực hiện trong working tree (2027-01-01)

- [x] P1: chạy lại toàn bộ baseline 205 test; ba fixture tổng hợp nhịp nhanh/chậm/đều. Ghi số tuyệt đối median/P90 trong báo cáo; không thay thế 1.2.
- [ ] P1: nghe nguồn thật, chốt mốc độc lập, metadata máy, đo đủ ba mode/lần đầu-replay, nhóm nhanh/chậm/ngân/stress.
- [x] P2.1: red test vượt biên cuối; writer atomically reject, bảo vệ hàng xóm và cập nhật đúng slice.
- [x] P2.2: rollback timing snapshot gốc; unit test khôi phục chính xác và không ghi đè snapshot qua nhiều update.
- [ ] P2.2: xác nhận tích hợp full AppState sau drift → CC thất bại → DSP OFF, CC switch & clear cache; Hybrid hiện không được ghi/học.
- [x] P2.3: test key cold-lock ổn định và đổi biên/nguồn; save/load bằng thư mục cache tạm theo key trước/sau lock, apply exact và rollback thành công.
- [x] P2.4: test exact-only cả phát và cache warm-start; không tính các câu chỉ giống chữ. Cache đổi v3, không ghi chorus templates.
- [x] P2.5: epoch riêng + test guard same track/seek khác epoch; test toàn bộ generation cũ vẫn đạt.
- [ ] P2.5: mô phỏng/hành vi tích hợp với độ trễ worker thật, chapter/CC đến muộn, kiểm tra seek UI.
- [x] P3.1: đối chiếu trọng số parser/learner trên fixture độc lập (median/P90 ms): Việt 42/201 → 8/176; Anh 107/170 → 206/268; CJK 103/107 → 103/107. CJK đo theo 3 token 2 chữ do parser nhóm, không theo từng chữ. Giữ parser vì kết quả lẫn tốt/xấu, chưa nghe.
- [ ] P3.2–3.3: chưa mở rộng Hybrid provenance/mode (thiếu căn cứ DP sẽ cải thiện ở vùng này); guard cũ giữ nguyên. Worker input/count/cache/event dùng cùng giới hạn eligible 2–32 từ đối với LRC. Prosody không là điều kiện học.
- [ ] P3.4–3.5: đã áp dụng exact theo câu đã kết thúc, replay cache; cần nghe và đo lại để chốt hiệu quả. Export vẫn bám lựa chọn save thủ công của người dùng, không có proposal realtime.
- [ ] P4: chưa thử A+B, không có đủ bằng chứng để chọn công thức detector/tham số thật.
- [ ] P5: chưa nghiệm thu thủ công/tài nguyên, chưa chốt bản phát hành.

Nhật ký bổ sung: test CJK đầu tiên giả định 5 từ và fail (parser thực tế nhóm 2/3 ký tự); dùng 6 ký tự chia 3 token, 3 mốc riêng rồi chạy lại. Không sửa parser để làm đẹp metric. Cold-lock disk replay chỉ dùng cache tạm với synthetic fixture. Kết quả tự động sau cập nhật: 211/211 test. Quyết định giữ chức năng export enhanced exact cũ khi người dùng bấm save thay vì tự loại timing đã học; vì B chưa tồn tại, không có lịch thử tạm để lưu.

- Rà soát cuối P2.2: thứ tự xóa anchor (kể cả chỉ xóa anchor không reset rate) phải bỏ snapshot/session học cũ trước khi áp candidate mới. Reset toàn bộ xóa theo key hiện hành trước khi đổi map; không để apply_online_candidate flush và tạo lại cache vừa xóa. Giữ hành vi export khi người dùng chủ động save. Đã sửa, chạy lại vòng Rust test/Clippy/release; lần release trung gian trước sửa đã bị dừng chủ động, không dùng làm kết quả bản cuối.

- P5 xác nhận tự động cuối trên working tree tại c6ba916: 211/211 Rust test, Clippy all-targets -D warnings pass, release locked offline pass (2 phút 47 giây). File native/target/release/float-lyric.exe, 2394112 byte, SHA256 5F6731F4316FAF4A987122FA8C0DEDDAD49A9565E33E56BEFC7E5C18A01836F7. User chọn hoàn thành phần tự động trước và tự nghe sau. Giữ P1/P2/P3/P5 chưa đóng các mục nghiệm thu tích hợp/thủ công, P4 chưa chạy. Không commit, không tự chốt ngưỡng chất lượng hay tài nguyên.
- [x] P5 — test toàn bộ, Clippy nghiêm, release build và git diff --check.
- [ ] P5 — đo tài nguyên runtime và nghe thật: người dùng tự kiểm tra sau theo phiếu trong báo cáo.

- 2027-01-01 · P1 thực địa (một phần): [6 ca người dùng](../investigations/2027-01-01-field-test-six-cases.md) và hai báo cáo Gemini cho thấy lỗi độ phủ/cấu trúc, nguồn chữ và prosody phải tách khỏi pacing. HEAD `c6ba916`, working tree chưa commit; 6/6 test Hybrid/lặp/plain mục tiêu pass. Chưa có mốc nghe độc lập, thông tin bản chạy, đo tài nguyên; không đánh dấu P1/P5 hoàn tất. Chỉ cập nhật docs, không sửa runtime. Bước tiếp theo: R1–R3 trong điều tra trước việc mở quyền Hybrid; R4 đánh giá prosody độc lập rồi R5 tiếp P3 tầng A. Tầng B vẫn giữ điều kiện cũ.

### Checklist bổ sung từ thực địa

- [x] Ghi nhận 6 ca, phân tầng lỗi, đối chiếu mã và đề xuất nghiên cứu, chạy test mục tiêu.
- [ ] Hoàn tất R1–R3 và retest ca mất lời/rate/nguồn chữ; link kết quả vào report 2.5.
- [ ] Hoàn tất R4 kiểm tra prosody độc lập, rồi R5 đánh giá A; không dùng test thiếu câu làm bằng chứng pacing đạt hay không đạt.

- 2027-01-01 · Tiếp theo phản hồi: triển khai bước bảo vệ R1, chẩn đoán R2, ưu tiên rate và exact block R3 tại `c6ba916`, xem [điều tra](../investigations/2027-01-01-field-test-six-cases.md). Test đỏ đã tái hiện; không thay DSP Prosody/DP hay mở quyền học Hybrid. R4/R5 và nghiệm thu thực địa còn mở. Sau kiểm chứng tự động, người dùng retest cùng nguồn và cung cấp chẩn đoán nếu còn lỗi.

- Bổ sung trước build cuối: đổi khóa CC cache thành `cc2|r1|...` (giữ cấu trúc lưu bounded v2) tại enqueue và apply, để map cũ không bỏ qua kiểm tra repeat/coverage. Không xóa cache/mốc chỉnh tay; cache cũ không được đọc bằng key mới. Test `new_alignment_cache_identity_does_not_reuse_pre_repeat_maps`; đã dừng build release trung gian chủ động trước khi chạy lại full test/Clippy/release cho source cuối.

- Xác nhận tự động tiếp R1–R3: 216/216 và Clippy -D warnings pass; chưa có phép đo mới về P3 pacing; release đang build. Bước tiếp theo retest bằng bản mới, R2 điều tra từ chẩn đoán; R4/R5 vẫn chưa mở.

**Kết quả release cuối:** `cargo build --release --locked --offline --manifest-path native/Cargo.toml` pass (3 phút 23 giây). File `native/target/release/float-lyric.exe`, 2.408.448 byte (+14.336 byte so với bản P3 trước 2.394.112), SHA256 `57D9D0C6C6972DC26DADF3385D84028C31A47FB4C6879D87982269E2998146FB`; HEAD `c6ba916`, working tree chưa commit. `git diff --check` pass (cảnh báo LF/CRLF), 154 link nội bộ không hỏng. Không chạy app, không xóa cache, chưa đo hiệu năng/nhịp thật; người dùng thử bản release mới. Kết quả build trung gian đã dừng không dùng để nghiệm thu.

### Retest R2b (2027-01-02, HEAD c6ba916)

- [x] Sửa logic danh tính/version/plain fallback trước pacing; 220/220 test offline. [Điều tra và quyết định](../investigations/2027-01-01-field-test-six-cases.md), [plan P2.5](2027-01-01-project2.5-adaptive-alignment.md), [report P3](../reports/2027-01-01-project3-verification.md).
- [ ] Retest source/CC; Cool Kids đã được người dùng xác nhận ổn ở build trước, cần hồi quy build mới. Salt chưa chứng minh false lock; Wannabe cần period/phase lặp, không mở rộng adaptive pacing bằng cách đoán rate. Chưa thay thuật toán prosody hay mở B. Bước tiếp theo kiểm chứng R2b, nghiên cứu R3b rồi R4.

- Nghiên cứu R3b/R2/R4: [ba prompt Deep Research có điều kiện kiểm chứng](../research/2027-01-02-field-test-followup-research-prompts.md). Ưu tiên period/phase bản lặp dài; chưa có tài liệu trả về.

- R2b release/Clippy pass, 220/220 test; hash và kích thước trong [report P3](../reports/2027-01-01-project3-verification.md). Chưa nghiệm thu nghe, không đóng P3.

## Ghi nhận ý tưởng người dùng — phối hợp DSP và Hybrid CC (2027-01-02)

- [x] Ghi rõ quyết định thiết kế trong [ADR](../decisions/2027-01-01-adaptive-pacing-scope.md): Text Authority tách Timing Authority; Hybrid xác minh câu/mốc và DSP đề xuất hiệu chỉnh cục bộ khi đủ tin cậy, không luôn ưu tiên DSP. Người dùng yêu cầu ghi lại; chưa yêu cầu triển khai ngay.
- [ ] P3.2–3.3: thiết kế provenance theo câu/từ, chỉ mở quyền vùng nội suy có biên xác minh; giữ CC/manual protected, không ghi đè map. Kiểm cả trường hợp đồng thuận, DSP lệch nhỏ đáng tin, DSP nhầm onset, xung đột lớn; một writer và guard hiện có. Chưa đổi runtime.
- [ ] P3.4–3.5: so lịch gốc/DP exact và cache replay, định lượng sai số/coverage, thử seek, drift, CC đổi nguồn và toggle; chỉ chốt ngưỡng bằng đo, không copy ngưỡng minh họa 150/500ms, 80% thành production. Giữ B/P4 hoãn nếu A đủ; không mặc định B đã đạt.
- [ ] P5: nghiệm thu nghe + tài nguyên + release decision. P3 chưa hoàn tất. Mốc tự động gần nhất 220/220 + Clippy + release, chưa xác nhận timing/natural prosody bài thật trên build mới. Cool Kids được xác nhận cảm nhận ở build R1–R3 cũ; retest R2b vẫn mở. Wannabe period/phase và Salt false-lock là ca upstream cần phân biệt khỏi Pacing, không đánh dấu đã giải quyết.
- Hai tài liệu Deep Research đã được gửi (tên trong ADR), mới xem phần mở đầu; chưa audit toàn bộ, chưa dùng số mô phỏng thay benchmark repo. Lượt này chỉ sửa tài liệu tại HEAD `c6ba916`, không build/chạy test Rust lại; liên kết [spec](../specs/2027-01-01-project3-adaptive-pacing-design.md), [audit](../investigations/2027-01-01-adaptive-pacing-audit.md), [retest](../investigations/2027-01-01-field-test-six-cases.md), [report](../reports/2027-01-01-project3-verification.md). Tiếp tục từ việc còn mở sau khi kiểm tra Git/nguồn thực địa và thống nhất thử P3.2–3.5.

### Adaptive Pacing — đối chiếu hiện trạng và trọng tâm nghiên cứu (2027-01-02)

- [x] Đọc lại parser/learner, guard mode, event sau câu, Kinetic cadence và báo cáo P1, tách rõ baseline ước lượng lần đầu, DP hậu nghiệm, visual cadence, Prosody. Cốt lõi nhịp realtime chưa bật; P3.1/3.2–3.5 chưa đóng, P4/B tùy chọn. Không suy từ 220 test thành chất lượng nghe thực tế.
- [x] Chuẩn bị [3 prompt Deep Research riêng Adaptive Pacing](../research/2027-01-02-adaptive-pacing-deep-research.md): causal first-listen/online timing tại biên câu (cao nhất), multilingual duration prior (ngắn), prosody tracker vs renderer (cao). Không lặp nghiên cứu loop/identity trước. Không thêm model/capture/renderer.
- [ ] Nhận kết quả; đối chiếu với fixture và source đang có. Thực hiện P3.1/3.2–3.5 theo hướng tối giản, test cue-only eligible/word-offset protected, đánh giá A trước khi mở B. Cần phân biệt timing còn sai với visual nhấn yếu. Chưa có benchmark nghe thật; số P1 là fixture nhỏ, xem [report](../reports/2027-01-01-project3-verification.md).
- HEAD `c6ba916`, working tree đã có P3/R2b. Lượt này chỉ đọc mã/ghi tài liệu, không sửa runtime, không chạy lại suite/build hoặc thêm thuật toán. [Audit](../investigations/2027-01-01-adaptive-pacing-audit.md) · [Spec](../specs/2027-01-01-project3-adaptive-pacing-design.md) · [ADR](../decisions/2027-01-01-adaptive-pacing-scope.md). Bước tiếp theo: đánh giá nghiên cứu và nghiệm thu A với mốc thật (người dùng nghe), không đóng P3.


### 2027-01-02 — A+ bước 1 từ tài liệu Deep Research

- [x] Nhận và đối chiếu [báo cáo Gemini](../research/2027-01-02-adaptive-pacing-deep-research.md), [ADR](../decisions/2027-01-01-adaptive-pacing-scope.md), [spec](../specs/2027-01-01-project3-adaptive-pacing-design.md), [audit](../investigations/2027-01-01-adaptive-pacing-audit.md) và [report](../reports/2027-01-01-project3-verification.md). HEAD c6ba916, working tree đang có thay đổi từ trước.
- [x] P3.1 một phần: prior Việt dùng chung parser LRC thường/learner; 15 mốc mới 182/306→80/110, mẫu cũ median 42→51 (tail 201→155); Anh/CJK chưa đổi. Không áp giả định nén âm tiết/mora khác chưa kiểm chứng.
- [x] P3.4 một phần: DP hậu nghiệm warp pause chứng cứ hai phía, giới hạn corridor, Huber, dense/sparse abstention, anchor bảo vệ, bound cuối; cache namespace pacing-a1 riêng v3. Không ghi realtime. Gate đầu thử 80% toàn câu làm fail back-to-back; sửa tính interior không tính anchor và full 222 test đạt. Thêm hai fixture mới, giữ các test cũ, chuyển test module LRCLIB xuống cuối file để đáp ứng Clippy (không đổi logic provider).
- [x] P3.5 một phần: đối chiếu 3 nhóm cũ, A+ trên hai nhóm nhanh/chậm abstain (0/2 câu); nhóm đều giữ 36/36, bài giả lập pause tốt hơn. Báo cả mốc không update; không xem abstention là khớp đúng. [Bảng số đo, phiếu test](../reports/2027-01-01-project3-verification.md).
- [ ] P3.2/3.3 vẫn chờ provenance Hybrid, chưa mở quyền học cue-only. C/B/P4 hoãn; nếu có lỗi lạnh ở khoảng nghỉ/ngân dài, xem C trước; không thay renderer, Prosody, loop/rate, provider. P1/P5 nghe thật và tài nguyên vẫn mở; không chốt P3.
- [x] P5 kiểm tra tự động: 222/222 test offline, Clippy all-targets -D warnings và release locked offline pass (1 phút 13 giây); git diff --check pass (cảnh báo LF/CRLF). File native/target/release/float-lyric.exe, 2.416.640 byte, SHA256 E0FDC6D96E08E8FED03222F8C8B0D1F009B5AE2E491D15A1DC0D7831ABD3E545. HEAD c6ba916, chưa commit.

- [ ] P5 nghe cold/replay theo report; đo tài nguyên và quyết định có cần C, không đóng P3.

### 2027-01-02 — hỗ trợ người dùng thử

- [x] Thêm [nhật ký phản hồi và gói portable](2027-01-02-tester-feedback.md) để thu thập mốc nghe thực tế có kiểm chứng, mốc video/chapter, nguồn chữ, DSP/CC, timing, ghi nhận chủ động và nhận xét. Không thay thuật toán P3. Tạo exe root + ZIP. [Báo cáo test](../reports/2027-01-02-tester-feedback-verification.md): 222/222 Rust, Clippy, test JS, release + hash package đạt; chưa thử UI Chrome/Edge thật, chưa nghe/đo tài nguyên. HEAD c6ba916, chưa commit.
- [ ] Tiếp tục P3 nghe thật bằng báo cáo người dùng, lọc upstream (sai bài, lời, loop/rate) khỏi nhịp trong câu. Không ghi raw báo cáo người dùng vào docs.

- [x] Chuẩn bị bản v0.6.0 cho người dùng thử, gồm A+ và nhật ký phản hồi. [Plan release](2027-01-02-release-v0.6.0.md) · [Kiểm chứng](../reports/2027-01-02-release-v0.6.0-verification.md). Xác nhận 222 test, Clippy/JS, build/ZIP cục bộ; chưa push/tag vì quyền Git/DNS, chưa xác nhận release online. P3 chưa nghiệm thu nghe/hiệu năng.

- [Đối chiếu sau v0.6.0 và kế hoạch sửa lỗi trước khi nghiệm thu P3](2027-01-02-stabilization.md).
