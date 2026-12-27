# Float Lyric (Native Windows Direct2D Edition — v0.3.0)

Ứng dụng chạy nền siêu nhẹ (**~15–25 MB RAM**, **1 file `.exe` ~1.5–1.6 MB**, không dùng WebView2/Electron) hiển thị lời bài hát theo thời gian thực ở **một góc màn hình Windows**, xây dựng bằng **Rust + Direct2D / DirectWrite / DirectComposition + Windows SMTC**.

## Điểm nổi bật

- **Cực nhẹ RAM & 0% CPU khi dừng nhạc**: Vẽ trực tiếp bằng GPU Direct2D + DirectComposition (tự phục hồi sau Sleep/Hibernate/mất GPU device, có fallback WARP, cache RadialGradientBrush), Single-Instance Guard, tự ngắt vòng lặp vẽ khi nhạc dừng.
- **3 Kiểu hiển thị lời linh hoạt + Song ngữ**:
  - **Bắn chữ nghệ thuật (Mặc định)**: Các từ xuất hiện theo luồng đọc **trái → phải** ổn định, rõ chữ rồi trôi mờ mượt mà (có công tắc bật/tắt hiệu ứng hạt sáng).
  - **Cuộn câu êm (3 dòng kiểu Apple Music)**: Trôi dọc thẳng hàng, kèm dòng dịch/phiên âm và 3 chấm thở nhạc dạo.
  - **Karaoke 2 dòng gọn**: Tô sáng mượt từng từ bằng Direct2D clip rect, kèm dòng dịch song ngữ hoặc xem trước câu kế tiếp.
- **Tự động bắt nhạc toàn Windows (Event-driven SMTC) & Đa trang nhạc web**:
  - Lắng nghe trực tiếp sự kiện WinRT SMTC (phản hồi < 20ms, chống treo, ngoại suy chính xác cho bài > 3 phút), hỗ trợ **ghim / bỏ qua từng ứng dụng** từ menu khay hệ thống.
  - Đi kèm Chrome/Edge Extension v1.2.1 (`youtube-extension/`) tự động bắt phụ đề YouTube CC (kể cả mốc từng từ `tOffsetMs`, an toàn SPA, dừng khi quảng cáo & **tự tắt lời ngay khi đóng tab YouTube**), và đồng bộ chuẩn trên **Spotify Web, Zing MP3, NhacCuaTui, SoundCloud, Apple Music Web, Bilibili**.
  - Cầu nối Localhost (`127.0.0.1:18973`) bảo mật chặt (không `CORS *`, bắt buộc `application/json`, giới hạn kết nối & payload 1 MB) + Watchdog tự dừng nếu trình duyệt đóng đột ngột.
- **Hệ thống Nguồn lời Word-Level Đa tầng (Bật/Tắt từng nguồn trong menu)**:
  0. Kéo thả thủ công **`.lrc` / `.ttml` / `.yrc` / `.krc` / `.txt`** trực tiếp vào khung (lưu vĩnh viễn theo từng bài tại `%APPDATA%\FloatLyric\overrides`, luôn ưu tiên trên YouTube CC)
  1. Phụ đề YouTube CC (khi cài Extension)
  2. Cache ổ đĩa cục bộ có TTL (`%APPDATA%\FloatLyric\lrc_cache`, negative cache 24h, plain cache 7 ngày, tự dọn file cũ)
  3. **AMLL TTML DB (CC0)** — Kho lời từng âm tiết + dịch thuật của cộng đồng (cache chỉ mục 24h, tra cứu < 3ms trên RAM)
  4. **LRCLIB** Exact & Parallel Smart Search 2 chiều (tiếng Việt, CJK, Unicode)
  5. **NetEase Cloud Music** — Hỗ trợ **YRC từng chữ** + **`tlyric`/`romalrc`** (dịch & phiên âm)
  6. **Kugou Music (HTTPS)** — Giải mã **KRC từng chữ** (`krc1` + XOR + zlib thuần Rust) + block dịch `[language:]`
  7. Dự phòng **`plainLyrics`** ước lượng nhịp
- **Trải nghiệm Windows Overlay hoàn thiện**:
  - **Ẩn nền hoàn toàn & Hover-to-Reveal**: Khi mở khóa chỉ hiện viền kéo nhẹ khi rê chuột vào; khi **Khóa xuyên chuột (`Ctrl+Alt+L`)** ẩn sạch 100% khung/viền, xuyên chuột hoàn toàn và tự **làm mờ chữ nhẹ khi rê chuột qua** để dễ bấm nội dung phía sau.
  - **Chặn tràn viền màn hình & Hít góc từ tính**: Kéo/co giãn luôn gọn trong vùng làm việc (không đè Taskbar, không văng khỏi màn hình, tự hít êm vào các góc).
  - **Tự ẩn khi chơi game Fullscreen** (`SHQueryUserNotificationState`), **Khởi động cùng Windows**, tự phục hồi icon khay khi `explorer.exe` khởi động lại (`TaskbarCreated`).
  - Phím tắt toàn cục: `Ctrl + Alt + L` (Khóa/Mở), `Ctrl + Alt + H` (Hiện/Ẩn), `Ctrl + Alt + [` / `]` (Lùi/Sớm lời ±0.10s).

---

## Cấu trúc dự án

- `native/` — Ứng dụng Windows thuần Rust + Direct2D/DirectComposition (`float-lyric.exe`)
  - `src/providers/` — Module hóa nguồn lời (`amll.rs`, `lrclib.rs`, `netease.rs`, `kugou.rs`)
  - `src/zlib_inflate.rs` — Bộ giải nén zlib/DEFLATE thuần Rust không dependency ngoài (cho Kugou KRC)
- `youtube-extension/` — Chrome / Edge Manifest V3 Companion Extension

## Cách dùng ngay

1. Chạy trực tiếp file thực thi:
   `native/target/release/float-lyric.exe`
2. *(Tùy chọn — khuyên dùng cho YouTube có phụ đề CC)* Cài Extension cho Chrome / Edge:
   - Mở `chrome://extensions` (hoặc `edge://extensions`)
   - Bật **Developer mode (Chế độ dành cho nhà phát triển)**
   - Chọn **Load unpacked (Tải tiện ích đã giải nén)** → trỏ vào thư mục `youtube-extension/`.

## Biên dịch & Kiểm thử từ mã nguồn

Yêu cầu: Rust toolchain (`stable-x86_64-pc-windows-msvc`) và Visual Studio Build Tools (C++).

```powershell
# Chạy toàn bộ unit test (LRC/YRC/KRC/TTML, zlib/DEFLATE, AMLL index, Unicode/CJK matcher, HTTP Bridge, MediaClock, Screen clamp)
cargo test --manifest-path native/Cargo.toml

# Kiểm tra Clippy nghiêm ngặt
cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings

# Build bản release siêu gọn (LTO + strip)
cargo build --release --manifest-path native/Cargo.toml
```
