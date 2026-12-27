# Float Lyric — Native Windows Floating Lyrics Overlay (Rust + Direct2D)

> **~1.66 MB single `.exe`** · **~20–35 MB RAM (WARP low-RAM mode)** · **0% CPU when paused** · **Zero Electron / Zero WebView2 / Zero .NET Runtime**

Ứng dụng hiển thị lời bài hát & phụ đề nổi theo thời gian thực ở một góc màn hình Windows, viết thuần **Rust + Direct2D / DirectWrite / DirectComposition + Windows SMTC**, tối ưu đặc biệt cho cả máy yếu CPU/iGPU lẫn màn hình tần số quét cao 120/144/165Hz.

<!-- Thêm ảnh/GIF demo của bạn tại đây, ví dụ:
![Float Lyric Demo](docs/demo.gif)
-->

---

## Điểm nổi bật (Highlights)

- **Siêu nhẹ & Mượt chuẩn VSync (0% CPU khi dừng nhạc)**:
  - Chuyển nóng ngay trong menu giữa **Tiết kiệm RAM (CPU/WARP ~60 FPS — không nạp driver iGPU, chỉ ~20–35 MB RAM)** và **GPU phần cứng (60/120/144/165Hz · ~0.3% CPU)**.
  - Đồng bộ trực tiếp nhịp quét màn hình qua **`DCompositionWaitForCompositorClock`** (tự fallback **`DwmFlush`** trên Windows 10), ngủ trên `Condvar` (**0% CPU**) khi tạm dừng, giới hạn trần texture Direct2D (6 MB) và tự `Trim()` GPU khi nghỉ.
  - Tự phục hồi sau Sleep/Hibernate/mất GPU device, hỗ trợ DPI đa màn hình, Single-Instance Guard.

- **3 Chế độ hiển thị lời + Song ngữ**:
  - **Bắn chữ nghệ thuật (Kinetic 3-Zone — Mặc định)**: Từng từ trôi lên bằng động học tích phân vận tốc đơn điệu (êm mượt, không giật cục giữa câu nhanh/chậm), quả cầu cực quang chạm vào chữ mới bung trọng âm theo nhịp hát, giải va chạm 2D không đè chữ/không cắt mép.
  - **Cuộn câu êm (Soft Scroll 3 dòng kiểu Apple Music)**: Trôi dọc mượt bằng lò xo giảm chấn, kèm dòng dịch/phiên âm và 3 chấm thở nhạc dạo.
  - **Karaoke 2 dòng gọn**: Tô sáng từng từ chính xác trên nhiều dòng nhờ `IDWriteTextLayout::HitTestTextRange`, kèm dòng dịch hoặc câu kế tiếp.

- **Đồng bộ nhạc toàn Windows + YouTube CC + List nhạc Mô tả + Remix Sync**:
  - **Windows SMTC (Event-driven)**: Tự động bắt mọi trình phát nhạc (Spotify, Apple Music, YouTube/Chrome/Edge, Zing MP3, SoundCloud, VLC, PotPlayer, foobar2000...), hỗ trợ `playbackRate`, ghim / bỏ qua từng ứng dụng.
  - **Động cơ Đồng bộ Remix / Speed Up / Slowed (0 MB RAM thêm)**:
    - Tự phân loại bản Remix / Vinahouse / Speed Up / Slowed / Nightcore / Live / Cover và tránh va chạm cache với bản gốc.
    - Tự ước lượng tốc độ lời (`lyric_rate`) cho bài **Speed Up / Slowed / Nightcore**, mở rộng bù trễ **±60 giây** (cắt gọn intro MV / DJ).
    - **Tap-to-Sync (`Ctrl+Alt+T`) & Neo câu theo đoạn**: Bấm đúng lúc ca sĩ vào hát câu đầu hoặc bấm trực tiếp câu đang hát trên popup để nhảy qua DJ drop, tự giải tốc độ 2 điểm, và **lưu thành file `.lrc` cố định** cho các lần nghe sau.
  - **Chrome / Edge Companion Extension (`youtube-extension/`)**:
    - Bắt phụ đề **YouTube & YouTube Music CC từng từ (`tOffsetMs`)**, bỏ qua quảng cáo, **tự động kết nối lại tab YouTube đã mở sẵn** khi bật/Reload/mở extension (không cần F5!).
    - **Tự đọc List tên nhạc trong phần mô tả / Chapters YouTube**: Với video Nonstop / Vinahouse / Lofi Mix / Full Album có mốc giờ trong mô tả, extension tự đổi bài, tính vị trí tương đối và tìm lời cho từng bài (hoặc bấm chọn bài 1-click trên popup đối với list không có mốc giờ).
    - **Trang `🎛️ Chỉnh App` trực tiếp**: Chỉnh bù trễ ±60s, tốc độ Remix, neo câu, chọn màu tự do (`#RRGGBB`), đổi chế độ, cỡ chữ, độ mờ nền, bật/tắt nguồn lời qua cầu nối cục bộ bảo mật `127.0.0.1:18973`.
    - *(Bonus)* **Read Mode & Đọc Truyện/Báo TTS (`Alt+Shift+R`)**: Trích xuất chương sạch trên mọi trang web và đồng bộ đọc nền `chrome.tts` lên góc màn hình.

- **Hệ thống Nguồn lời Word-Level Đa tầng (Progressive Race)**:
  0. Kéo thả file **`.lrc` / `.ttml` / `.yrc` / `.krc` / `.txt`** trực tiếp vào khung (lưu vĩnh viễn tại `%APPDATA%\FloatLyric\overrides`)
  1. Phụ đề **YouTube CC** (khi cài Extension)
  2. Cache ổ đĩa phân biệt độ dài bài + nguồn đang bật có TTL thông minh
  3. **AMLL TTML DB (CC0)** — Quét streaming từ đĩa (~0 MB RAM), hỗ trợ tìm tiếng Việt không dấu, kiểm tra độ dài & lọc `xml:lang`
  4. **LRCLIB** Exact & Smart Search song song 2 chiều
  5. **QQ Music**, **NetEase Cloud Music (YRC từng chữ + `tlyric`/`romalrc`)**, **Kugou Music (KRC từng chữ giải mã XOR+zlib)** — chạy **Progressive Race** không bị 1 nguồn chậm làm treo cả app

- **Trải nghiệm Overlay hoàn chỉnh**:
  - Khóa xuyên chuột & ẩn 100% khung viền (`Ctrl+Alt+L`), tự làm mờ nhẹ khi rê chuột qua để dễ bấm nội dung phía sau.
  - Chặn tràn màn hình & hít góc từ tính đa màn hình, tự ẩn khi Fullscreen (Game Exclusive D3D lẫn Borderless / xem phim toàn màn hình), ẩn khỏi OBS/Zoom/Meet (`SetWindowDisplayAffinity`), khởi động cùng Windows.

---

## Phím tắt toàn cục (Global Hotkeys)

| Phím tắt | Chức năng |
|---|---|
| `Ctrl + Alt + L` | Khóa xuyên chuột & ẩn khung / Mở khóa chỉnh vị trí |
| `Ctrl + Alt + H` | Hiện / Ẩn khung lời nhạc |
| `Ctrl + Alt + [` / `]` | Lùi / Sớm lời ±0.10s |
| `Ctrl + Alt + T` | Tap-to-Sync (Neo câu đầu / Neo nhịp Remix ngay tại giây hiện tại) |
| `Alt + Shift + R` *(Extension)* | Đọc / Tạm dừng đọc trang web hiện tại (TTS) |

---

## Cách dùng nhanh (Quick Start)

1. Chạy file thực thi **`float-lyric.exe`** (từ [Releases](../../releases) hoặc tự biên dịch tại `native/target/release/float-lyric.exe`).
   > **Lưu ý Windows SmartScreen**: Vì file `.exe` mã nguồn mở chưa ký chứng chỉ số thương mại, Windows có thể hiện cảnh báo *Windows protected your PC* ở lần chạy đầu — chọn **More info → Run anyway** (hoặc tự biên dịch trực tiếp từ mã nguồn bên dưới).
2. *(Khuyên dùng cho YouTube / YouTube Music / Chỉnh App trực quan)* Cài Extension cho Chrome / Edge:
   - Mở `chrome://extensions` (hoặc `edge://extensions`)
   - Bật **Developer mode (Chế độ dành cho nhà phát triển)**
   - Chọn **Load unpacked (Tải tiện ích đã giải nén)** → trỏ vào thư mục `youtube-extension/`.

---

## Biên dịch & Kiểm thử từ mã nguồn (Build from Source)

Yêu cầu: Rust toolchain (`stable-x86_64-pc-windows-msvc`) và Visual Studio Build Tools (C++).

```powershell
# Chạy toàn bộ unit test (44+ tests)
cargo test --manifest-path native/Cargo.toml

# Kiểm tra Clippy nghiêm ngặt
cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings

# Build bản release siêu gọn (~1.66 MB, LTO + strip)
cargo build --release --manifest-path native/Cargo.toml
```

---

## Giấy phép (License)

Phát hành theo giấy phép **[MIT License](LICENSE)** — **Copyright (c) 2026 AcAndie**.  
Bạn được tự do sử dụng, chỉnh sửa và phân phối lại (vui lòng giữ thông báo bản quyền / credit tác giả). Phần mềm được cung cấp nguyên trạng (**"AS IS"**) và tác giả không chịu trách nhiệm bảo hành hay bất kỳ rủi ro nào phát sinh trong quá trình sử dụng.
