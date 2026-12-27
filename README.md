# Float Lyric (Native Windows Direct2D Edition — v0.4.0)

Ứng dụng chạy nền nhẹ (**~20–35 MB RAM ở chế độ Tiết kiệm RAM WARP** hoặc **~45–55 MB RAM với ~0.3% CPU ở chế độ GPU phần cứng**, **1 file `.exe` ~1.5–1.8 MB**, không dùng WebView2/Electron) hiển thị lời bài hát theo thời gian thực ở **một góc màn hình Windows**, xây dựng bằng **Rust + Direct2D / DirectWrite / DirectComposition + Windows SMTC**.

## Điểm nổi bật

- **Tối ưu RAM & CPU, mượt chuẩn VSync & 0% CPU khi dừng nhạc**:
  - Hỗ trợ chuyển nóng ngay trong menu giữa **Tiết kiệm RAM (CPU/WARP ~60 FPS — không nạp driver iGPU)** và **GPU phần cứng (60/120/144/165Hz · ~0.3% CPU)**; giới hạn trần texture nội bộ Direct2D (6 MB) và tự giải phóng bộ đệm GPU (`ClearResources` + `IDXGIDevice3::Trim`) khi đổi bài/tạm dừng/ẩn.
  - Đồng bộ nhịp quét thật của màn hình qua **`DCompositionWaitForCompositorClock`** (tự fallback sang **`DwmFlush`** trên Windows 10) thay vì `WM_TIMER` 16ms, và ngủ trên `Condvar` (**0% CPU**) khi nhạc dừng.
  - Tự phục hồi sau Sleep/Hibernate/mất GPU device, cache `IDWriteTextLayout` kiểu LRU gọn nhẹ dùng chung cho cả 3 chế độ, tự động fallback font `Segoe UI Variable Display` → `Segoe UI` trên Windows 10, Single-Instance Guard.
- **3 Kiểu hiển thị lời + Song ngữ**:
  - **Bắn chữ nghệ thuật (Bản sắc mặc định — 3-Zone)**: Từng từ phóng nhanh từ mép dưới, trôi êm rõ nét ở vùng đọc giữa rồi tăng tốc tan mờ ở mép trên, kết hợp nhấn trọng âm theo nhịp hát, giải va chạm chống đè chữ/chống cắt mép theo chiều rộng pixel thật và công tắc hiệu ứng ánh sáng cực quang.
  - **Cuộn câu êm (3 dòng kiểu Apple Music)**: Trôi dọc mượt mà bằng lò xo giảm chấn (spring physics), kèm dòng dịch/phiên âm và 3 chấm thở nhạc dạo.
  - **Karaoke 2 dòng gọn**: Tô sáng từng từ chính xác kể cả khi câu hát dài bị xuống nhiều dòng nhờ **`IDWriteTextLayout::HitTestTextRange`**, kèm dòng dịch song ngữ hoặc xem trước câu kế tiếp.
- **Tự động bắt nhạc toàn Windows (Event-driven SMTC) & YouTube CC**:
  - Lắng nghe trực tiếp sự kiện WinRT SMTC (không busy-poll, tự hủy đăng ký sạch khi thoát), hỗ trợ đầy đủ **`playbackRate` (0.75x–2.0x)**, ngoại suy chính xác cho bài >3 phút, hỗ trợ **ghim / bỏ qua từng ứng dụng** từ menu khay hệ thống (tự bắt mọi trình duyệt & app như Spotify, Apple Music, Zing MP3, SoundCloud, VLC, PotPlayer, foobar2000...).
  - Đi kèm Chrome/Edge Extension v1.5.0 (`youtube-extension/`) gọn nhẹ gồm **3 khả năng**:
    - **YouTube & YouTube Music CC**: bắt phụ đề YouTube CC từng từ (`tOffsetMs`), đồng bộ `playbackRate`, bỏ qua quảng cáo, tự gửi lại CC khi quay lại từ Trang chủ/TTS/Chạy thử, gửi theo sự kiện + heartbeat thưa, tắt lời ngay khi đóng tab kể cả sau khi Service Worker ngủ.
    - **Trang Chỉnh App trực tiếp (`🎛️ Chỉnh App`)**: khi liên kết với Float Lyric Windows, chỉnh ngay trên popup bù trễ lời (`−0.5s`/`−0.1s`/`0s`/`+0.1s`/`+0.5s` + thanh kéo mịn), đổi màu chủ đề & chọn màu tự do (`#RRGGBB`), đổi kiểu hiển thị, cỡ chữ, tốc độ bay, độ mờ nền, ghim góc, Chạy thử, Khóa/Ẩn khung và bật/tắt nguồn lời.
    - **Read Mode & Đọc Truyện/Báo TTS trên mọi trang web** *(on-demand `activeTab`, 0% chạy ngầm)*: bấm icon extension hoặc `Alt+Shift+R` (hoặc chuột phải đoạn chữ) để trích xuất chương truyện sạch (tự bỏ quảng cáo/watermark ẩn), đọc nền bằng `chrome.tts` (tự hiệu chỉnh nhịp + chọn giọng/tốc độ, mở Read Mode sạch, nút **Đọc chương sau** / tự qua chương) và đồng bộ trực tiếp lên Float Lyric ở góc màn hình.
  - Cầu nối Localhost (`127.0.0.1:18973`) bảo mật chặt (không `CORS *`, bắt buộc `application/json`, giới hạn kết nối & payload 1 MB) + Watchdog thông minh tự bàn giao sang SMTC nếu tab nền bị trình duyệt bóp timer.
- **Hệ thống Nguồn lời Word-Level Đa tầng Song song (Bật/Tắt từng nguồn trong menu)**:
  0. Kéo thả thủ công **`.lrc` / `.ttml` / `.yrc` / `.krc` / `.txt`** trực tiếp vào khung (lưu vĩnh viễn theo bài + độ dài tại `%APPDATA%\FloatLyric\overrides`, luôn ưu tiên trên YouTube CC)
  1. Phụ đề YouTube CC (khi cài Extension)
  2. Cache ổ đĩa cục bộ phân biệt **thời lượng bài (`duration_bucket`) + nguồn đang bật** có TTL (negative 24h, plain 7 ngày, synced 90 ngày, tự dọn file cũ)
  3. **AMLL TTML DB (CC0)** — Kho lời từng âm tiết của cộng đồng, **stream-scan từ đĩa (~0 MB RAM cố định)**, tự cập nhật nền bằng `ETag` không chặn tìm kiếm, parse chuẩn XML bằng `roxmltree` (hỗ trợ an toàn `<span>` lồng nhau)
  4. **LRCLIB** Exact & Parallel Smart Search 2 chiều (tiếng Việt, CJK, Unicode)
  5. **QQ Music** — Lời đồng bộ LRC + bản dịch có lọc ngôn ngữ & lọc remix/live/cover
  6. **NetEase Cloud Music** — Hỗ trợ **YRC từng chữ** + **`tlyric`/`romalrc`** (ưu tiên phiên âm cho nhạc CJK, bỏ bản dịch tiếng Trung thừa trên nhạc Việt/Âu Mỹ)
  7. **Kugou Music (HTTPS)** — Giải mã **KRC từng chữ** (`krc1` + XOR + `miniz_oxide` zlib có kiểm tra Adler-32) + block dịch `[language:]`
  8. Dự phòng **`plainLyrics`** ước lượng nhịp
- **Trải nghiệm Windows Overlay hoàn thiện**:
  - **Khung chỉnh rõ ràng & Khóa 1-click**: Khi mở khóa hiện khung chỉnh + nút `Khóa & Ẩn` 1-click; khi **Khóa xuyên chuột (`Ctrl+Alt+L`)** ẩn sạch 100% khung/viền, xuyên chuột hoàn toàn và tự **làm mờ chữ nhẹ khi rê chuột qua** để dễ bấm nội dung phía sau.
  - **Chặn tràn viền màn hình & Hít góc từ tính**: Kéo/co giãn luôn gọn trong vùng làm việc đa màn hình (không đè Taskbar, tự hít êm vào các góc).
  - **Tự ẩn khi Fullscreen (cả Exclusive D3D lẫn Borderless Fullscreen / xem phim toàn màn hình)** trên cùng màn hình, tùy chọn **Ẩn khỏi chia sẻ & quay màn hình (OBS/Zoom/Meet)** qua `SetWindowDisplayAffinity`, **Khởi động cùng Windows**, tự phục hồi icon khay khi `explorer.exe` khởi động lại (`TaskbarCreated`).
  - Phím tắt toàn cục: `Ctrl + Alt + L` (Khóa/Mở), `Ctrl + Alt + H` (Hiện/Ẩn), `Ctrl + Alt + [` / `]` (Lùi/Sớm lời ±0.10s).

---

## Cấu trúc dự án

- `native/` — Ứng dụng Windows thuần Rust + Direct2D/DirectComposition (`float-lyric.exe`)
  - `src/main.rs` — Điểm khởi chạy, single-instance guard, vòng lặp thông điệp Win32
  - `src/window.rs` — `wnd_proc` an toàn re-entrancy, VSync Compositor Pacer, Fullscreen/Capture Exclusion, clamp/snap đa màn hình
  - `src/state.rs` & `src/menu.rs` — Quản lý trạng thái ứng dụng, hòa giải SMTC/Extension, menu ngữ cảnh gọn theo ngữ cảnh
  - `src/clock.rs` & `src/smtc.rs` — Đồng hồ nội suy hỗ trợ `playbackRate` & WinRT SMTC event-driven
  - `src/renderer/` — Engine đồ họa Direct2D (`mod.rs`, `text_cache.rs`, `kinetic.rs`, `scroll.rs`, `karaoke.rs`)
  - `src/lrc.rs`, `src/lyrics.rs`, `src/providers/` — Parser LRC/eLRC/YRC/KRC/TTML (`roxmltree`) & 5 nguồn lời (`amll.rs`, `lrclib.rs`, `qqmusic.rs`, `netease.rs`, `kugou.rs`)
- `youtube-extension/` — Chrome / Edge Manifest V3 Companion Extension (v1.5.0 — YouTube CC + Remote App Control + Read Mode & Web Story TTS Reader)

## Cách dùng ngay

1. Chạy trực tiếp file thực thi:
   `native/target/release/float-lyric.exe`
2. *(Tùy chọn — khuyên dùng cho YouTube / YouTube Music có phụ đề CC)* Cài Extension cho Chrome / Edge:
   - Mở `chrome://extensions` (hoặc `edge://extensions`)
   - Bật **Developer mode (Chế độ dành cho nhà phát triển)**
   - Chọn **Load unpacked (Tải tiện ích đã giải nén)** → trỏ vào thư mục `youtube-extension/`.

## Biên dịch & Kiểm thử từ mã nguồn

Yêu cầu: Rust toolchain (`stable-x86_64-pc-windows-msvc`) và Visual Studio Build Tools (C++).

```powershell
# Chạy toàn bộ unit test
cargo test --manifest-path native/Cargo.toml

# Kiểm tra Clippy nghiêm ngặt
cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings

# Build bản release siêu gọn (LTO + strip)
cargo build --release --manifest-path native/Cargo.toml
```
