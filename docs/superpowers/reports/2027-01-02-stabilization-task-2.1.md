# Float Lyric · Task 2.1 — Metadata, phiên bản và cache

02/01/2027 · [Plan](../plans/2027-01-02-stabilization.md#đợt-2--phiên-bản-bài-cấu-trúc-câu-và-xuất-file) · [Mục lục](../../README.md) · [Audit H10/H11/M5.3](audit-antigravity.md) · [F2](2027-01-02-stabilization-f2.md) · [Điều tra 6 ca nghe](../investigations/2027-01-01-field-test-six-cases.md) · [Thiết kế P3](../specs/2027-01-01-project3-adaptive-pacing-design.md) · [Quyết định phạm vi](../decisions/2027-01-01-adaptive-pacing-scope.md)

## Mốc và mục tiêu

Nhánh `fix/post-v0.6.0-stabilization`, HEAD `9396c12`; 1.4/review/F2 vẫn ở working tree. Kiểm status, lưu baseline (255 test, file nguồn và diff) trong `.superpowers/sdd/2027-01-02-stabilization/task-2.1-baseline/` (ignored). Không sửa parser timing, DSP, giao diện hay định dạng override. Mục tiêu: tăng khả năng tìm đúng bài; tránh xác nhận nhầm phiên bản; lỗi nguồn tạm thời không biến thành cache âm dài hạn.

## Quyết định và phạm vi thực hiện

| Vấn đề | Cân nhắc và lựa chọn |
|---|---|
| H10 Unicode | Dùng `NormalizeString` NFKC của Win32 đã có trong crate `windows`, chạy fast path ASCII, chữ thường và folding tiếng Việt. Không thêm phụ thuộc mới vào lockfile, không chuẩn hóa chuỗi hiển thị tại chỗ. Dùng chung cho token/scorer/query dedup/prefilter; NFD, ký tự fullwidth, JSON escape và dấu tổ hợp không bị bỏ trước khi scorer chạy. Language detection dùng dạng Unicode hợp nhất nhưng không bỏ dấu. |
| H10 lọc tiêu đề | Chỉ bỏ cụm boilerplate có tín hiệu rõ, không loại toàn số, một ký tự, từ Việt thông dụng hay HOT. Bỏ suffix phiên bản có ngữ cảnh khỏi giả thuyết tên/ca sĩ mới. DJ: cắt trên cùng buffer chữ thường, duyệt mọi lần trùng đúng ranh giới; Vinahouse/Club/EDM là style, không phải tên remixer. |
| H10/H11 phiên bản | Giữ `VersionKind` theo chiến lược timing (Original, LinearTempoShift, StructuralRemix), nhưng bộ tag và tên remixer phân biệt Acoustic/Remix/Speed Up và named remix. `Original Mix`/`Original Version` là bản gốc nếu không có tag khác. Catalog chỉ chấp nhận cùng version/tag/name; nguồn lời có thể dùng bản studio làm reference cho alternate, nhưng không coi alternate khác hoặc remix không đúng tên là exact match. Không tăng ngưỡng score để cứu một mẫu. |
| H11 cache | Tách `lookup_signature` ra khỏi `track_signature` cũ dùng cấu hình, map và manual override; giữ cách tính legacy để không đổi đường dẫn dữ liệu người dùng. Key cache lời mới `v4|r3`, key catalog `cat_v3` chứa title/artist, tag đã sort, version_kind, remixer, locale và duration bucket. Bỏ qua cache tự động cũ thay vì đụng vào file; không migrate cache âm thiếu bằng chứng. TTL catalog âm 30 phút, dương vẫn 30 ngày. |
| H11 lỗi nguồn | `LookupCompletion` chỉ cho phép miss khi các bước đã hoàn thành, không ghi cache âm khi download timeout/429/403/5xx, payload lỗi, malformed, candidate chưa probe hoặc early win bị bộ lọc sau đó loại. Kết quả dương hợp lệ vẫn được dùng dù một nguồn khác lỗi; không thêm retry vô hạn. NetEase/Kugou/QQ kiểm dữ liệu tải lời; catalog kiểm response có mảng kết quả thật và mọi nguồn đã hoàn thành, kể cả Global khi đã thử. AMLL index không mở được/partial download cũng không xác nhận miss. Không giả định trả HTTP 200 là đủ. |
| M5.3 liên quan lookup | Catalog match cập nhật giả thuyết có version/remixer với title/artist chuẩn ở vị trí đầu; giữ giả thuyết ban đầu làm fallback. AMLL chưa có index khi bắt đầu race: vẫn trả lyric hợp lệ từ nguồn khác, nhưng không ghi positive cache dài hạn với bitmask AMLL đang bật. Khi index sẵn sàng, lần tra cứu sau sẽ thử lại. |

Legacy helper chỉ phục vụ ID lưu bền, không dùng làm policy lookup mới. Không đổi schema override, config, CC cache, learned-word cache hay bản phát hành. M5.3 còn config sanitize, hash CC/DSP timeline, autostart sau di chuyển EXE: không xử lý trong 2.1; xem mốc 3.1/3.3. F3 vẫn dành cho tổ chức provider/parser sau khi có regression, không tách tiếp file lớn trong bản sửa này.

## Kiểm chứng

- Baseline 255/255 Rust. Trước khi sửa đảo ba assertion B4/B5/B7 và chạy `cargo test ... repro_b`: ba test mới kỳ vọng hành vi đúng thất bại (B9 vẫn là repro lỗi khác). Sau sửa đổi tên ba regression H10, không bỏ test.
- 268/268 Rust cuối, không skip; `cargo clippy --offline --locked --all-targets -- -D warnings` đạt. 13 test mới gồm: NFC/NFD/compatibility/JSON escape/single digit; version tags và ngữ cảnh/name; key riêng biệt và cache hash; completion (timeout thật bằng future in-memory không có mạng, retry mới); catalog mismatch key/malformed/negative TTL; NetEase/Kugou/QQ payload lỗi; legacy override và cache fixture đĩa; catalog rebase; AMLL cold cache.
- Test cache tạo thư mục tạm, ghi fixture cache âm thế hệ cũ, xác nhận key mới bỏ qua, ghi positive retry, bản Acoustic vẫn miss. Xác nhận file override cũ truy cập được và bytes không đổi. Không đọc/ghi cache thật để kiểm chứng.
- CI extension (JS/DOM/manifest và 5 CJS) đạt; các lỗi reproduction chờ Đợt 2/3 vẫn giữ nguyên. `cargo build --release --offline --locked` đạt. Chạy package script `-SkipBuild` trong thư mục cô lập; ZIP đủ 15 entry, hash 13/13 file extension và EXE khớp bản build.
- `git diff --check` đạt (cảnh báo LF/CRLF). HEAD vẫn `9396c12`; chưa commit vì workspace Git read-only; không push/phát hành, không đổi root EXE/dist.

## Giới hạn và bước tiếp theo

Chưa thử request tới dịch vụ thật, Chrome/Edge, SMTC hay chất lượng lyric nghe thực tế. Các lỗi network đã được kiểm bằng response fixture, mô phỏng timeout và policy, không coi là kiểm chứng API live. Kiểm độ phủ và CPU/latency AMLL trên index lớn thật vẫn mở (prefilter tiếp tục streaming, không giữ toàn bộ index RAM; chuẩn hóa bổ sung có thể tăng chi phí quét). Phân biệt phiên bản phụ thuộc metadata cung cấp, không thể nhận biết remix bị đặt tên như bản gốc; các lựa chọn bảo thủ có thể trả ít kết quả hơn khi nguồn thiếu tag. Nghiệm thu chưa thay thế yêu cầu máy thật ở Milestone 1/P3. Tiếp theo: Task 2.2, F3 theo kế hoạch; commit tách riêng khi có quyền.

Tiếp nối: [Task 2.2 — parser, xuất Enhanced LRC và tokenizer](2027-01-02-stabilization-task-2.2.md).

**Theo dõi Verify Milestone 2:** [Báo cáo review](2027-01-02-stabilization-milestone2.md). M2-R1a/R1b/R2 còn RED ở metadata ưu tiên và named remixer.

**Kết quả sau sửa review:** [Verify Milestone 2](2027-01-02-stabilization-milestone2.md) đạt gate tự động. M2-R1a/R1b/R2 đã sửa, metadata ưu tiên có điều kiện, tên remixer so đủ tên; cache lyrics r4 và catalog cat_v4. Nghiệm thu thật và commit còn mở.
