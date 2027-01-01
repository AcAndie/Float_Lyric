# Kiểm chứng nhật ký thử nghiệm và gói portable

2027-01-02 · HEAD `c6ba916`, chưa commit. [Plan / thiết kế / điều tra / quyết định](../plans/2027-01-02-tester-feedback.md) · [Plan P3](../plans/2027-01-01-project3-adaptive-pacing.md) · [Report P3](2027-01-01-project3-verification.md) · [Mục lục](../../README.md).

## Kiểm tra tự động

- `cargo test --locked --offline --manifest-path native/Cargo.toml --quiet`: 222/222 đạt.
- `cargo clippy --locked --offline --manifest-path native/Cargo.toml --all-targets -- -D warnings`: đạt.
- `node --check` tất cả JS extension, `node tests/playback-clock.cjs`, `node tests/tracklist-cc.cjs`, `node tests/feedback.cjs`: đạt. Fixture tổng hợp kiểm tab/video/chapter mismatch, mốc media vs video, ad, clock stale, app cũ/offline, SMTC, link không có playlist/token, không xuất lyric/log. Mock DOM/storage/clipboard kiểm form lưu, copy một, copy nhiều và xóa một; không phải test Chrome thật.
- `cargo build --release --locked --offline --manifest-path native/Cargo.toml`: đạt (1 phút 14 giây). `scripts/package-release.ps1 -SkipBuild`: đạt. Gói cuối chứa 15 file; hash từng file extension trong ZIP trùng nguồn, hash exe trong ZIP trùng release và exe root. `git diff --check` đạt với cảnh báo LF/CRLF.

| Sản phẩm | Byte | SHA256 |
|---|---:|---|
| `float-lyric.exe` | 2418688 | `7835eef1c7858de7c8404c6ea8db0e7b6893ada9778c368061accd5ccdaba6d9` |
| `dist/FloatLyric-v0.5.0-win64.zip` | 1327665 | `f0d6b7d2cd79097f8bb01a19a3d35cafed6e890b5d312367311423df9dcf6402` |

Version extension 1.7.0, native v0.5.0, build label `2027-01-02-feedback1`. Gói chia sẻ để lại `dist/SHA256SUMS.txt`. Không đẩy GitHub release, không ký số, không sửa cache người dùng. Không thêm model hay thay thuật toán P3; thay đổi app chỉ thêm feedback context read-only. Không khẳng định đã nghiệm thu thực tế.

## Test thủ công còn mở

1. Thoát app cũ, mở exe root. Reload extension phiên bản 1.7.0 ở chrome://extensions hoặc edge://extensions; reload tab video cũ nếu thiếu content script mới. MỞ bài đang phát và bấm Ghi nhận góp ý ở một mốc nhận biết được. Không được tự pause/seek video.
2. Xem mốc video, link có `t`, tốc độ playback và lyric rate; so với video thật. Thử video dài/chapters, tốc độ 1.5x, tab khác và ad. Kiểm app mismatch bị bỏ và ghi rõ; không được copy title/timing của bài khác. Nếu app offline, ghi được nhận xét, không giả có trạng thái app.
3. Nhập đánh giá (kể cả thành công), lưu, mở Đã lưu sau khi đóng popup/trang, lưu thêm ghi nhận khác, copy một rồi copy tất cả, dán vào trình soạn thảo tự xem trước. Xóa một mục, mục khác còn. Thử bỏ thay đổi chưa lưu, lỗi clipboard, đồng thời mở hai trang feedback. Lưu ý ghi nhận/nhận xét nằm trong storage của extension cài đặt này, có thể mất nếu gỡ extension hoặc xóa dữ liệu. Giới hạn 100 mục; chủ động copy rồi xóa để tạo chỗ.
4. Giải nén ZIP trên một máy Windows khác, kiểm hash và cài extension unpacked, xác nhận app mở, bridge kết nối, menu phản hồi hoạt động; nếu cần, dùng gói đã xác minh nguồn. Chưa thử máy khác, không xác nhận tương thích toàn bộ cấu hình Windows/Chrome/Edge.

Kết quả này không thay cho P3 nghe thật hoặc đo các ca nguồn lời/loop/remix. Không chép lời nhạc, audio hoặc báo cáo người dùng nguyên bản vào docs.
