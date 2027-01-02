# Float Lyric — Verify Milestone 2 và review nhánh

Ngày: 02/01/2027. Nhánh `fix/post-v0.6.0-stabilization`, HEAD `9396c12`; phần triển khai 1.4/F2/2.1–2.4 vẫn trong working tree, chưa commit. Phạm vi lượt này là kiểm chứng và review các tương tác của Đợt 2, không triển khai F3 hoặc tự sửa runtime.

Liên kết: [mục lục](../../README.md), [plan ổn định](../plans/2027-01-02-stabilization.md), [audit gốc](audit-antigravity.md), [Milestone 1](2027-01-02-stabilization-milestone1.md), [F2](2027-01-02-stabilization-f2.md), [2.1](2027-01-02-stabilization-task-2.1.md), [2.2](2027-01-02-stabilization-task-2.2.md), [2.3](2027-01-02-stabilization-task-2.3.md), [2.4](2027-01-02-stabilization-task-2.4.md), [R3b](../plans/2027-01-01-project2.5-adaptive-alignment.md).

**Cập nhật sau sửa:** M2-R1a/R1b/R2/R3 đã sửa; gate tự động Milestone 2 **PASS** (302/302 Rust, Clippy, CI extension, release/package). Nghiệm thu thủ công vẫn mở; xem mục 5.

## Kết luận gate ở lượt review đầu (trước khi sửa)

**Bộ regression hiện hành và build/package PASS; Milestone 2 chưa đủ điều kiện đóng.** Bốn probe bổ sung RED, thuộc ba nhóm nguyên nhân đã xác minh trong 2.1/2.2. Tất cả phát hiện dưới đây dựa trên fixture synthetic, không kết luận tần suất trên nguồn thật. 2.3/2.4 đạt các ca đã cam kết; không phát hiện lỗi mới trong phạm vi review, không đồng nghĩa mọi biến thể đã được bao phủ. F3 nên đợi sửa các phát hiện để có baseline hành vi đúng trước khi di chuyển mã.

## 1. Kiểm chứng tự động, không skip test

| Cổng | Kết quả |
| --- | --- |
| `cargo test --offline --locked --manifest-path native/Cargo.toml --quiet` | 293/293 PASS, 0 ignored/filtered |
| `cargo clippy --offline --locked --manifest-path native/Cargo.toml --all-targets -- -D warnings` | PASS |
| Toàn block `Verify Chrome extension` trong workflow release | PASS: JS, manifest, DOM và 5 CJS. Các repro JS-1c/4a/4c còn giữ kỳ vọng lỗi của Đợt 3, không coi đây là đã sửa chúng. |
| `cargo build --release --offline --locked --manifest-path native/Cargo.toml` | PASS (artifact hiện hành up-to-date) |
| `scripts/package-release.ps1 -SkipBuild` trong bản sao cô lập | PASS: 15 entry; 13 file extension và EXE khớp SHA256, 1 hướng dẫn không rỗng. SHA256 EXE `5026B39518DBC3CBAE36EFEDB2C04B97A074395385955E45408D65800AF652B3`. |
| `git -c core.safecrlf=false diff --check` | PASS |
| 4 probe mới, lọc `milestone2_review_` | **4 RED**, 293 test hiện hành lọc ra trong lượt probe. Không cộng 4 probe vào số test PASS. |

Đối chiếu tên test: 255 tại `f2-baseline/tests-after.txt` → 293 tại `milestone2-review/tests.txt` trong `.superpowers/sdd/2027-01-02-stabilization/` (ignored). 248 tên giữ nguyên, 45 tên mới, 7 tên cũ không còn: B4/B5/B7 đổi thành 3 regression H10, B9 đổi thành regression B9, 2 H7 đổi tên thành regression clock, `repro_lrc_parser_and_export_bugs` được thay bằng fixture theo định dạng (prefix, YRC orphan, dense plain, CJK round-trip, offset, Thai/Hebrew/Arabic). Không có tên test mất không giải thích được trong phép đối chiếu này; không khẳng định tất cả hành vi đã được kiểm exhaustively.

## 2. Phát hiện review cần sửa trước F3

| ID | Ưu tiên | Bằng chứng và hệ quả |
| --- | --- | --- |
| M2-R1a | Cao — 2.1/H10/H11 | `providers/resolver.rs:159–186`: nhánh manual override (được mô tả là ưu tiên cao nhất) tính `query_tags` từ title/artist *gốc*, không dùng version rõ ràng của tên sửa tay. Probe video không tag, tên sửa tay có `(Acoustic)` trả tập tag rỗng. `version_candidate_compatible` sau đó loại bản Acoustic như phiên bản không yêu cầu; có thể nhận/cache bản Original dưới key của truy vấn sửa tay. |
| M2-R1b | Cao — 2.1/H10/H11 | `providers/resolver.rs:220–252,360–372`: khi Content ID được chấp nhận làm metadata ưu tiên và raw title không có tag, version của track attribution không đi vào `ResolvedTrack.query_tags`, `version_kind` hoặc `requested_remix`. Probe Content ID báo Acoustic nhưng tag vẫn rỗng. Không kết luận mọi bản Content ID nên thắng tag remix rõ ràng trên video. |
| M2-R2 | Cao — 2.1/H10 | `providers/mod.rs:1404–1410`: `matches_named_remix` chỉ kiểm chuỗi có chứa một suffix theo token. Tên remixer riêng biệt `Beta Alpha` vẫn khớp yêu cầu `Alpha`, làm `conflicts_named_remix` trả false. Bộ lọc catalog và lyric candidate có thể để bản remix khác đi qua. Probe kiểm trực tiếp policy, chưa gọi API hoặc chứng minh một match thực tế. |
| M2-R3 | Trung bình — 2.2/M4 | `lrc/mod.rs:1713,1801–1815`: walker chỉ đệ quy khi span cha **không có begin**. Khi span cha có begin/end và hai span con có timing, nó collect text của cả subtree thành một token. Probe span cha 3–6s, hai span con 3–3,5s và 5–5,5s cho 1 bubble thay vì 2; onset thứ hai không tồn tại để xuất LRC hoặc render theo từ. Fixture cũ dùng wrapper không timing nên không phát hiện. |

Các probe tạm được thêm vào hai module test thích hợp rồi khôi phục byte-for-byte sau chạy. Một lần compile đầu thiếu import của 2 kiểu metadata (không phải bằng chứng lỗi sản phẩm), sau khi bổ sung import, cả 4 probe chạy và thất bại với assertion hành vi. File probe synthetic được lưu tại `milestone2-review/provider-probes.rs` và `milestone2-review/ttml-probe.rs` trong thư mục evidence ignored nói trên. Tên test:

- `milestone2_review_explicit_manual_acoustic_version`: `resolve_local` phải giữ tag Acoustic từ tên override rõ ràng khi video không chứa version.
- `milestone2_review_content_id_acoustic_version`: `resolve_local` phải giữ Acoustic từ attribution được chọn khi raw title không có version.
- `milestone2_review_different_named_remix_with_shared_suffix`: `conflicts_named_remix` phải từ chối tên đầy đủ khác dù có chung token cuối.
- `milestone2_review_timed_ttml_wrapper_preserves_child_onsets`: `parse_ttml_full` phải có 2 bubble và onset thứ hai 5s trong mẫu wrapper có timing và hai con có timing.

## 3. Đề xuất sửa nhỏ, không mở rộng phạm vi

- R1a/b: cân nhắc chỉ hợp nhất mọi tag hoặc luôn ưu tiên Content ID. Cả hai đều có thể gán nhầm khi Content ID là bài studio nhưng video là remix. Chọn kiểm tra chính sách nguồn/trust có điều kiện: version chỉ định rõ từ manual override, rồi tag rõ trên video, rồi attribution được chấp nhận nếu không mâu thuẫn; đồng bộ resolver, named remixer, lookup key, reference badge. Giữ fallback studio có nhãn; kiểm manual query không tag để không làm mất version của video; vô hiệu cache tự động đã dùng quyết định sai nếu cần, không đổi key override thủ công.
- R2: so named descriptor đầy đủ bằng normalization dùng chung khi cả hai bên có tên rõ; không mở rộng fuzzy name, giữ trường hợp style hoặc thiếu tên theo policy bảo thủ. Test tên giống một phần/ghép nhiều tên, và khớp đúng đủ tên.
- R3: duyệt timed descendant trước khi coi span cha là token; dùng timing cha làm fallback nếu không có con timed. Giữ thứ tự hiển thị, dấu câu, loại translation/roman/background khỏi primary và kiểm round-trip; không viết lại parser.
- Chỉ làm xanh gate sau khi giữ các probe thành regression và chạy lại toàn bộ Rust/Clippy/JS, release/package. Không nới ngưỡng CC hoặc thay thuật toán loop để sửa các lỗi metadata/TTML.

## 4. Giới hạn và việc tiếp theo

- Chưa chạy Chrome/Edge/Windows overlay, nguồn provider thật, nghe thực tế, seek/restart video dài, hoặc đo CPU/RAM. Các cổng manual A/B/C và P3/R4/R5 còn mở. Chưa nghiệm thu audio-only repeat; không suy chu kỳ nếu thiếu bằng chứng CC.
- Chưa commit/push, Git HEAD không đổi. Không ghi đè EXE ở root hoặc ZIP dist sản phẩm; chỉ tạo package cô lập. Không tạo PR hay phát hành phiên bản.
- Mốc tiếp theo: sửa R1a/R1b/R2/R3, chạy Verify Milestone 2 lại, sau đó F3. Phần rà soát 2.3/2.4 không yêu cầu sửa mới ở lượt này; giữ fixture làm baseline.

## 5. Sửa các phát hiện và kiểm chứng lại (02/01/2027)

Tiếp tục từ HEAD `9396c12`, trên working tree hiện hành; lưu snapshot trong `milestone2-fix-baseline/` dưới thư mục evidence ignored. Người dùng yêu cầu sửa bốn phát hiện và chạy lại trước khi chuyển F3. Giữ 4 probe thành test thật, chạy lọc `milestone2_review_` trước sửa: cả 4 RED như lượt review. Không thay đổi kỳ vọng để làm xanh test.

| Phát hiện | Quyết định và phạm vi sửa |
| --- | --- |
| R1a/R1b | `providers/resolver.rs`: chọn nhất quán một nguồn version; explicit manual query (kể cả Original Mix/Version) thắng, manual không tag giữ version video, không dùng Content ID chưa được nhánh manual chấp nhận. Nếu không sửa tay, explicit version video thắng bản studio/alternate từ Content ID; chỉ dùng version trong track/artist của attribution được chọn khi video không nêu version. Đồng bộ tags, VersionKind, named remixer và hypotheses; tên sửa tay không tag vẫn tạo truy vấn remixer theo tên đã sửa, không dựa vào tên upload cũ. Không hợp nhất các tag mâu thuẫn; giữ studio reference có nhãn. |
| R2 | `providers/mod.rs`: so tên remixer đầy đủ sau normalization, ưu tiên descriptor rõ từ field title trước pipe tiếp theo. Nhận biết bracket, pipe và dash có ranh giới. Không tìm token suffix rời rạc. Đánh đổi: title có chữ Remix nhưng không xác định rõ ranh giới tên remixer (hoặc chỉ ghi style) không được coi là đúng *named remix*; vẫn có thể dùng bản studio có nhãn theo policy. Không fuzzy-match tên. |
| R3 | `lrc/mod.rs`: kiểm descendants primary timed trước khi dùng time range của span cha; đệ quy tới span con, chỉ dùng timing cha khi không có primary timed child. Bản dịch/roman/background không kích hoạt chia token; thu secondary dưới cả timed leaf, vẫn loại chúng khỏi primary. Giữ khoảng trắng, dấu câu và timing gốc có thể biểu diễn, dùng chung tokenizer/grouping cũ. Không viết lại parser hay thay các ngưỡng CC/DSP. |
| Cache | `v4\|r3` → `v4\|r4` (automatic lyrics), `cat_v3` → `cat_v4` (catalog), `cc2\|r2` → `cc2\|r3` (TTML parse geometry có thể đổi khi bytes nguồn không đổi). Đánh dấu Original được chỉ định tường minh trong lookup signature để không đụng metadata không tag; named remixer từ artist nếu title không có tên. Không đổi legacy `track_signature`, schema, file override/config; không xóa cache thật. |

- Kiểm tự động bước đầu: 4/4 probe cũ PASS; thêm 5 test đối chứng (manual/Content ID có xung đột, timed wrapper/secondary với 2 fixture, cache positive/negative revision trước). Tổng **302/302 Rust**, Clippy all-targets `-D warnings` PASS. Kiểm round-trip TTML giữ cả hai onset/end, gap, punctuation, secondary (sai số trong độ phân giải centisecond). Catalog cũng từ chối tên remixer chung hậu tố nhưng khác đầy đủ.
- Đối chiếu lại danh sách `milestone2-review/tests.txt` → `milestone2-fix-baseline/tests-after.txt`: 293 tên đều giữ nguyên + 9 tên mới, không thiếu/đổi tên. Extension toàn block CI + 5 CJS PASS; các reproducer Đợt 3 vẫn là việc riêng.
- Chưa thử provider live, overlay, nghe thật, seek/restart hoặc đo CPU/RAM. Không đổi định dạng override, không ghi đè root EXE/dist, không commit/push. F3 không triển khai trong lượt này.

**Gate cuối:** release build offline locked PASS (1 phút 21 giây); ZIP cô lập 15 entry, 13 extension + EXE khớp SHA256, 1 hướng dẫn không rỗng; SHA256 EXE `C8AE4A187D7D88337E0C213A6D7596EA7676D340CC5FD1D1845CC697856737E7`. `git diff --check` PASS. 302/302 test, 0 ignored/filtered. Không có probe RED còn mở trong phạm vi M2-R1a/R1b/R2/R3. **Milestone 2 đạt gate tự động; F3 có baseline 302 test để tiếp tục.** Manual A/B/C, P3, R4/R5 và commit vẫn mở.
