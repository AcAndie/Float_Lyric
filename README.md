# Float Lyric (Native Windows Direct2D Edition)

Ứng dụng chạy nền siêu nhẹ (**~15–25 MB RAM**, **1 file `.exe` ~1.5–2.5 MB**, không dùng WebView2/Electron) hiển thị lời bài hát bắn từ dưới lên theo thời gian thực ở **một góc màn hình Windows**, xây dựng bằng **Rust + Direct2D / DirectWrite / DirectComposition + Windows SMTC**.

## Điểm nổi bật

- **Cực nhẹ RAM & 0% CPU khi dừng nhạc**: Vẽ trực tiếp bằng GPU Direct2D + DirectComposition, chỉ 1 tiến trình duy nhất, tự ngắt vòng lặp vẽ khi nhạc tạm dừng.
- **Hỗ trợ Phụ đề YouTube (CC) & Đa trang nhạc web**: Đi kèm Chrome/Edge Extension (`youtube-extension/`) tự động bắt phụ đề CC trên YouTube (kể cả mốc từng từ `tOffsetMs`, bỏ qua quảng cáo `.ad-showing`) và đọc chính xác vị trí mili-giây trên **Spotify Web, Zing MP3, NhacCuaTui, SoundCloud, Apple Music Web, Bilibili**.
- **Tự động bắt nhạc toàn Windows qua SMTC + Tìm lời 6 tầng**:
  0. File `.lrc` kéo thả thủ công trực tiếp vào khung (lưu vĩnh viễn theo từng bài tại `%APPDATA%\FloatLyric\overrides`)
  1. Phụ đề YouTube CC (khi cài Extension)
  2. Cache ổ đĩa cục bộ (`%APPDATA%\FloatLyric\lrc_cache`)
  3. LRCLIB Exact & Smart Search **2 chiều** (`Tên Bài - Ca Sĩ` lẫn `Ca Sĩ - Tên Bài` + `Chỉ Tên Bài`)
  4. **NetEase Cloud Music** & **Kugou Music** (phủ mạnh V-Pop, C-Pop, J-Pop, K-Pop)
  5. Dự phòng **`plainLyrics`** ước lượng nhịp khi bài chưa có bản đồng bộ timestamp
- **Xuyên chuột (Click-through) & Khay hệ thống (System Tray)**:
  - `Ctrl + Alt + L`: Khóa / Mở khóa xuyên chuột (hoạt động cả khi đang chơi game/làm việc).
  - `Ctrl + Alt + H`: Hiện / Ẩn khung lời nhạc.
  - `Ctrl + Alt + [` / `Ctrl + Alt + ]`: Lùi / Sớm lời ±0.10s (tự lưu riêng cho từng bài hát).
  - **Chuột phải** vào khung (khi mở khóa) hoặc icon **khay hệ thống** để đổi góc màn hình, màu cực quang, cỡ chữ, tốc độ bay, độ mờ nền và bật chế độ **Chạy thử bắn chữ**.

---

## Cách dùng ngay

1. Chạy trực tiếp file thực thi:
   `native/target/release/float-lyric.exe`
2. *(Tùy chọn — khuyên dùng cho YouTube có phụ đề CC)* Cài Extension cho Chrome / Edge (1 lần):
   - Mở `chrome://extensions` (hoặc `edge://extensions`)
   - Bật **Developer mode (Chế độ dành cho nhà phát triển)**
   - Chọn **Load unpacked (Tải tiện ích đã giải nén)** → trỏ vào thư mục `youtube-extension/` trong project này.

## Biên dịch lại từ mã nguồn

```bash
# Chạy unit test lõi LRC & YouTube CC
cargo test --manifest-path native/Cargo.toml

# Build bản release siêu gọn (LTO + strip)
cargo build --release --manifest-path native/Cargo.toml
```
