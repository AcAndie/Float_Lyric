# Nhật ký thử nghiệm và gói portable

2027-01-02 · HEAD `c6ba916`, working tree đã có Project 3 A+. [Mục lục](../../README.md) · [Plan P3](2027-01-01-project3-adaptive-pacing.md) · [Report P3](../reports/2027-01-01-project3-verification.md) · [Kiểm chứng feedback](../reports/2027-01-02-tester-feedback-verification.md).

## Điều tra và quyết định

Popup cũ chỉ có `/diagnostics` + clipboard ở Cài đặt, kèm log và placeholder nhận xét, không có lịch sử; mốc native có thể là chapter tương đối, không phải video tuyệt đối. Gói ZIP đã có EXE cấp ngoài, nhưng repo chỉ có EXE sâu trong `native/target/release`, dễ gây khó tìm và dùng nhầm bản.

Chọn nút chung đầu popup (kể cả app offline), mở trang feedback riêng để popup đóng không làm mất nội dung đang soạn. Chụp tại thời điểm bấm: đọc media state từ content script cùng `/state` mới, không dùng popup poll cũ hoặc `t=` URL. Chỉ ghép app khi cùng video/chapter, tab và clock lệch tối đa 5 giây; nếu không đủ bằng chứng bỏ context app, không tự tua, không pause. Với SMTC không có ID YouTube, lấy thông tin app nếu hiện không ở tab YouTube. Không bổ sung endpoint ghi, permission, máy chủ hay telemetry; giữ nút chẩn đoán log cũ ở Cài đặt với nhãn rõ để dùng riêng khi chủ động cần log.

## Thiết kế

- `feedback-core.js`: mẫu dữ liệu v1 whitelist, chỉ link YouTube canonical + `t` theo số giây thực, không lấy playlist/query tùy ý hay URL tab ngoài YouTube; không copy `syncPreviewLines`, raw payload, audio hay log. Hai thời gian video/app/lyric clock, playback rate/lyric rate, nguồn chữ, nhận diện, DSP/CC, chế độ, offset, ứng viên và build. Mốc không xác định khi đang quảng cáo, video chưa sẵn sàng hoặc content script phiên bản cũ.
- `feedback.html/js/css`: danh sách ghi nhận, chọn loại (kể cả thành công), nhận xét tùy ý, xem trước, lưu/copy một hoặc tất cả đã lưu, xóa từng mục với xác nhận. Snapshot được lưu ngay; nhận xét cần bấm lưu hoặc lưu & copy; cảnh báo rời trang khi chưa lưu. Mỗi key `fl.feedback.v1.<uuid>` độc lập, giới hạn 100 bản, 3000 ký tự nhận xét; không tự xóa lịch sử. Không gửi lên mạng. Người dùng tự kiểm tra nội dung trước khi chia sẻ; không ghi báo cáo người dùng vào docs.
- `AppRemoteState.feedbackContext`: thêm dữ liệu read-only, không thay quyền bridge, không đổi thuật toán P3. Build label `2027-01-02-feedback1`, extension 1.7.0; giữ version native 0.5.0, không tag/publish.
- Đóng gói giữ cấu trúc source và target; script tạo `float-lyric.exe` tại repo root (gitignored), ZIP trong `dist` với exe, extension và guide cùng cấp; hash copy root phải trùng binary build. Không xóa cache/dữ liệu, không di chuyển source. Stage unique và cleanup giới hạn trong dist.

## Checklist và nhật ký

- [x] Audit popup, bridge read-only, thời gian chapter/video và package script.
- [x] Implement snapshot, form và history; bổ sung test logic whitelist, link an toàn, ad/missing, mismatch tab/video/chapter, SMTC, stale clock, UI bindings; mock editor save/copy/copy all/delete.
- [x] Cập nhật workflow kiểm tra extension, script tạo launcher/ZIP, hướng dẫn người dùng.
- [x] Hoàn tất kiểm chứng release và package hash tại [report](../reports/2027-01-02-tester-feedback-verification.md): 222/222 Rust, Clippy + JS syntax + 3 script test, release 1m14s, ZIP 15 file, hash root/release/ZIP trùng. Sửa snapshot CC đọc trực tiếp và cache scope trước lần đóng gói cuối, chạy lại test JS và kiểm hash từng file. HEAD `c6ba916`, chưa commit.
- [ ] Thử thực tế Chrome/Edge: mở extension mới, ghi nhận nhiều bài (kể cả offline), thử seek, video ad và multiple tabs; kiểm tra lưu sau đóng trình duyệt; copy và dán sang trình soạn thảo để xem trước; đối chiếu mốc video và status cùng phiên. Kiểm tra ZIP trên máy khác, xác nhận SmartScreen/OS và extension. P3 nghe thủ công vẫn chưa hoàn thành.

- [x] Tiếp theo yêu cầu phát hành: tăng native v0.6.0, extension 1.7.0, build và đóng gói bản mới đã đạt. [Plan release](2027-01-02-release-v0.6.0.md) · [Report](../reports/2027-01-02-release-v0.6.0-verification.md). HEAD vẫn c6ba916; không commit/push được do giới hạn quyền Git/DNS. Test Chrome/Edge thật vẫn mở.
