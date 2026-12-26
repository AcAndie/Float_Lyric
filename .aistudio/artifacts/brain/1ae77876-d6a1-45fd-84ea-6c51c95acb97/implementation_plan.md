# LumiLyric — Nâng Cấp Kiến Trúc Nhận Diện Nhạc & Đồng Bộ Chuẩn Wallpaper Engine

Nâng cấp LumiLyric theo đúng kiến trúc 3 tầng độc lập của các hình nền động chuyên nghiệp: **Tầng Nhận Diện Media (Wallpaper Engine SMTC + Local WebSocket Bridge)**, **Tầng Tra Cứu Lời Đa Tầng (LRCLIB chuẩn thời lượng + Enhanced LRC từng từ)**, và **Tầng Đồng Hồ Nội Suy 60fps** — giữ trọn bố cục lời nối liền theo 1 đường thẳng không khung với dải ánh sáng trượt mượt.

---

## Quyết định đã xác nhận trước khi triển khai

> [!IMPORTANT]
> Kế hoạch dưới đây tổng hợp đầy đủ các lựa chọn bạn đã xác nhận ở bước trước và áp dụng chính xác 3 khâu kỹ thuật từ đặc tả của bạn.

- **Cơ chế chạy làm hình nền (Đã xác nhận)**: Hỗ trợ song song cả **Wallpaper Engine Native SMTC** (tự động kích hoạt khi nạp vào Wallpaper Engine) lẫn **Local WebSocket Bridge** (`ws://127.0.0.1:8973` — tương thích WebNowPlaying, Spicetify và Userscript trình duyệt).
- **Nguồn phát đa ứng dụng trên Windows (Đã xác nhận)**: Tự động bắt metadata, ảnh bìa, trạng thái phát và mốc thời gian từ mọi ứng dụng hỗ trợ Windows SMTC (Spotify, Apple Music, YouTube trên trình duyệt, Foobar2000...) cũng như các tab trình duyệt thông qua Userscript cầu nối.
- **Enhanced LRC từng từ (Đã xác nhận)**: Nâng cấp bộ giải mã LRC để đọc chuẩn thẻ `<mm:ss.xx>` (word-by-word) và tô sáng mượt từng chữ ngay trên dải lời thẳng không khung, đồng thời giữ tương thích mượt với LRC theo dòng thông thường.
- **Bộ xuất gói chạy sẵn (Đã xác nhận)**: Tích hợp sẵn công cụ tải về trong 1 cú nhấp gồm tệp cấu hình Wallpaper Engine (`project.json`), cầu nối WebSocket cục bộ (hỗ trợ cả đọc file `.lrc` offline) và Userscript tiêm trình duyệt (YouTube / YouTube Music / SoundCloud / Spotify Web).
- **Bảo toàn tính năng hiện có (Mặc định)**: Giữ nguyên hoàn toàn giao diện lời thẳng không khung + ánh sáng trượt thẳng, chế độ dán link YouTube/Spotify, tìm lời LRCLIB thủ công, tải file nhạc cục bộ và 3 bản nhạc mẫu tích hợp.

---

## 1. Tổng quan & Kiến trúc 3 Khâu Độc Lập

- **Khâu 1 — Đọc Metadata & Timeline (Media Adapter Layer)**:
  - **Wallpaper Engine SMTC + WASAPI Audio**: Tự động đăng ký đầy đủ 5 listener chính chủ của Wallpaper Engine khi phát hiện môi trường Web Wallpaper (`wallpaperRegisterMediaPropertiesListener`, `wallpaperRegisterMediaThumbnailListener`, `wallpaperRegisterMediaPlaybackListener`, `wallpaperRegisterMediaTimelineListener`, và `wallpaperRegisterAudioListener` để nhận trực tiếp mảng 128 dải tần FFT stereo từ WASAPI Loopback làm cực quang nhảy theo nhạc hệ thống).
  - **Local WebSocket Bridge**: Kết nối tới cổng cục bộ có thể tùy chỉnh (mặc định `ws://127.0.0.1:8973`), tự động kết nối lại theo cơ chế lùi thời gian (exponential backoff), hiểu định dạng JSON chuẩn của LumiLyric cũng như gói tin phổ biến từ WebNowPlaying / Spicetify (bao gồm cả trường hợp bridge gửi thẳng lời nhạc nội bộ hoặc file `.lrc` cục bộ).
- **Khâu 2 — Tra Cứu & Đối Khớp Lời Đa Tầng (Smart Lyrics Pipeline)**:
  - Chạy chuỗi truy vấn dự phòng 3 tầng chống lấy nhầm bản remix/live:
    1. **Tầng 1 (Khớp chính xác)**: Gọi `/api/get` của LRCLIB với bộ 4 tham số `(track_name, artist_name, album_name, duration)`.
    2. **Tầng 2 (Làm sạch tiêu đề + Khớp thời lượng ≤ 2 giây)**: Tự động lọc rác như `(Official MV)`, `[Lyrics]`, `(feat. ...)`, `- Topic`, `Remastered`, sau đó tìm trên LRCLIB và ưu tiên tuyệt đối bản có `syncedLyrics` với độ lệch `|duration_kết_quả - duration_đang_phát| ≤ 2s`.
    3. **Tầng 3 (Tìm mở rộng)**: Tìm theo từ khóa tổng hợp và chọn kết quả có `syncedLyrics` gần thời lượng nhất.
  - **Hoạt động độc lập trong Wallpaper Engine**: Khi chạy trên server web sẽ gọi qua proxy máy chủ; khi chạy offline dưới dạng Web Wallpaper cục bộ trong Wallpaper Engine (không có backend Express), ứng dụng tự động gọi trực tiếp `https://lrclib.net/api/*` từ trình duyệt Chromium của Wallpaper Engine và lưu đệm (cache) kết quả để đổi bài tức thì không bị trễ.
- **Khâu 3 — Đồng Hồ Nội Suy & Enhanced LRC Engine (Sync Engine)**:
  - **Nội suy cục bộ 60fps**: Ngay khi SMTC hoặc WebSocket gửi về mốc `position`, hệ thống ghi nhận `(basePosition, receivedAt = performance.now(), state)`. Trên từng khung hình `requestAnimationFrame`, khi đang `PLAYING`, vị trí thực được nội suy bằng `position = basePosition + (now - receivedAt) / 1000`. Nếu tín hiệu mới từ SMTC/Bridge lệch quá ngưỡng `0.35s` (khi người dùng tua nhạc) hoặc đổi trạng thái `PAUSED`/`STOPPED`, đồng hồ lập tức đồng bộ lại (resync) không giật cục.
  - **Giải mã Enhanced LRC (`<mm:ss.xx>`)**: Phân tách chính xác từng từ kèm mốc bắt đầu/kết thúc. Nếu file LRC chỉ có mốc theo dòng, hệ thống tự nội suy tiến độ mượt theo tỷ trọng độ dài từ để dải sáng luôn trôi liền mạch.

---

## 2. Trải nghiệm người dùng & Thiết kế thị giác

### Giữ trọn sân khấu Không Khung Thẳng Hàng + Nâng cấp hiển thị từng từ

- **Sân khấu lời liền mạch (Không khung)**: Toàn bộ lời bài hát vẫn nằm trong một không gian trong suốt duy nhất không đường viền, các cụm lời nối liền sát nhau theo đúng 1 đường thẳng đứng trôi từ dưới lên, đi kèm dải ánh sáng cực quang và đốm sáng trượt thẳng dọc đường dẫn bên trái.
- **Hiệu ứng sáng từng từ (Word-by-Word Illumination)**: Khi bài hát có Enhanced LRC, từng từ trong cụm đang hát sẽ bừng sáng rực rỡ nối tiếp nhau đúng thời điểm ca sĩ nhả chữ, tạo cảm giác karaoke sắc nét mà không cần thêm bất kỳ khung bao nào làm rối nền cực quang.
- **Ngăn kéo Nguồn Nhạc — Thêm Tab "Wallpaper Engine & Bridge"**:
  - **Bảng trạng thái kết nối rõ ràng**: Hiển thị tình trạng nhận diện môi trường Wallpaper Engine (SMTC + WASAPI) và công tắc bật/tắt kết nối Local WebSocket Bridge (ô nhập địa chỉ `ws://127.0.0.1:8973`, trạng thái kết nối thực và nút thử lại).
  - **Bộ giả lập kiểm thử nhanh (SMTC & Enhanced LRC Test)**: Một nút thử ngay trên trình duyệt để mô phỏng luồng sự kiện SMTC (cập nhật tên bài, mốc thời gian thô theo giây, đồng hồ nội suy 60fps và lời Enhanced LRC sáng từng từ) giúp bạn kiểm chứng toàn bộ cơ chế trước khi đưa vào Wallpaper Engine.
  - **Khu vực xuất gói chạy sẵn (1-Click Download)**:
    1. Tải **`project.json`** (cấu hình chuẩn Wallpaper Engine đã bật `supportsaudioprocessing` và quyền đọc Media Integration).
    2. Tải **`lumilyric-bridge.mjs`** (tiến trình cầu nối WebSocket cục bộ cổng `8973`, tự đọc file `.lrc` cục bộ cạnh file nhạc nếu có và nhận dữ liệu từ trình duyệt/app).
    3. Tải **`lumilyric-browser.user.js`** (Userscript cài vào Tampermonkey/Violentmonkey để đọc trực tiếp `currentTime` mili-giây từ YouTube, YouTube Music, SoundCloud và Spotify Web rồi bắn qua WebSocket `8973`).
- **Tối giản tuyệt đối (Zero-Pill & Auto-Hide Zen)**: Tuân thủ nguyên tắc không nhãn viên thuốc trang trí, dùng văn bản sạch ngăn cách bằng dấu `·`, thanh điều khiển tự ẩn mượt sau vài giây để toàn bộ màn hình desktop thuần khiết như một hình nền sống.

---

## 3. Các quyết định kỹ thuật & Đánh đổi

- **Quyết định 1: Bộ điều phối nguồn phát thống nhất (Unified Media Clock)**
  - *Cách tiếp cận*: Tập trung hóa mốc thời gian của cả 5 nguồn (Wallpaper Engine SMTC, Local WebSocket Bridge, YouTube IFrame, Audio cục bộ, Nhạc mẫu) qua một đối tượng đồng hồ nội suy duy nhất (`InterpolatedMediaClock`).
  - *Lý do*: Tránh xung đột khi chuyển đổi nguồn phát và giải quyết triệt để hiện tượng giật chữ khi Windows SMTC chỉ cập nhật `position` mỗi 1 giây.
  - *Phương án đã cân nhắc*: Dùng trực tiếp giá trị `position` thô từ SMTC (gây khựng nhịp và lệch chữ rõ rệt).

- **Quyết định 2: Chiến lược gọi LRCLIB kép (Backend Proxy + Standalone Fallback)**
  - *Cách tiếp cận*: Xây dựng endpoint `/api/lyrics/match` thực hiện đối khớp 3 tầng (Exact → Cleaned + Duration ≤ 2s → Broad), đồng thời có nhánh gọi trực tiếp `https://lrclib.net/api/*` ở phía client khi ứng dụng chạy độc lập bên trong Wallpaper Engine.
  - *Lý do*: Đảm bảo ứng dụng hoạt động trơn tru cả khi truy cập qua web lẫn khi xuất ra chạy cục bộ trên Wallpaper Engine mà không cần chạy kèm server web.

- **Quyết định 3: Tách riêng luồng Metadata (SMTC/Bridge) và luồng Sóng Nhạc (WASAPI/Web Audio FFT)**
  - *Cách tiếp cận*: Luồng metadata điều khiển bài hát và lời; luồng FFT (từ `wallpaperRegisterAudioListener` của Wallpaper Engine hoặc Web Audio `AnalyserNode` trên trình duyệt) chỉ điều khiển độ sáng và chuyển động của nền cực quang.
  - *Lý do*: Giữ đúng bản chất kiến trúc Wallpaper Engine — cực quang vẫn nhảy mượt theo bass/treble ngay cả khi đang ở đoạn nhạc dạo không có lời hoặc đang chuyển bài.

---

## 4. Kiến trúc kỹ thuật & Chiến lược dữ liệu *(Tài liệu tham khảo kỹ thuật)*

### Sơ đồ kiến trúc 3 tầng nâng cấp

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│                 KHÂU 1: NGUỒN PHÁT & PHÁT HIỆN MEDIA                         │
│                                                                              │
│  ┌──────────────────────────────┐     ┌───────────────────────────────────┐  │
│  │ Wallpaper Engine (Windows)   │     │ Local WebSocket Bridge (:8973)    │  │
│  │ • MediaProperties (SMTC)     │     │ • Userscript (YT/YTM/Spotify Web) │  │
│  │ • MediaPlayback & Timeline   │     │ • Spicetify / WebNowPlaying JSON  │  │
│  │ • AudioListener (WASAPI FFT) │     │ • Companion đọc file .lrc cục bộ  │  │
│  └──────────────┬───────────────┘     └─────────────────┬─────────────────┘  │
│                 │                                       │                    │
│                 ▼                                       ▼                    │
│  ┌────────────────────────────────────────────────────────────────────────┐  │
│  │              BỘ ĐIỀU PHỐI MEDIA (MediaIntegrationManager)              │  │
│  │  • Chuẩn hóa (title, artist, album, duration, position, playing)       │  │
│  │  • Chống gọi trùng khi metadata chưa đổi (track signature key)         │  │
│  └──────────────┬───────────────────────────────────────┬─────────────────┘  │
└─────────────────┼───────────────────────────────────────┼────────────────────┘
                  │ Metadata mới                          │ Position & State
                  ▼                                       ▼
┌────────────────────────────────────┐   ┌─────────────────────────────────────┐
│ KHÂU 2: ĐỐI KHỚP LỜI ĐA TẦNG       │   │ KHÂU 3: ĐỒNG HỒ NỘI SUY 60FPS       │
│ 0. Lời trực tiếp từ Bridge (nếu có)│   │ • basePosition + (now - receivedAt) │
│ 1. LRCLIB /api/get (Khớp chuẩn)    │   │ • Resync mượt khi lệch > 0.35s      │
│ 2. Làm sạch tên + Lệch duration≤2s │   │ • Đóng băng ngay khi PAUSED/STOPPED │
│ 3. Tìm mở rộng + Bộ nhớ đệm Cache  │   │ • Ánh xạ Enhanced LRC <mm:ss.xx>    │
└─────────────────┬──────────────────┘   └──────────────────┬──────────────────┘
                  │ LyricBubble[] (kèm words[])             │ interpolatedTime
                  ▼                                         ▼
┌──────────────────────────────────────────────────────────────────────────────┐
│         SÂN KHẤU CỰC QUANG KHÔNG KHUNG & DẢI ÁNH SÁNG TRƯỢT THẲNG            │
│  • Nền cực quang phản ứng FFT (WASAPI Loopback / Web Audio AnalyserNode)     │
│  • Lời nối liền 1 đường thẳng không khung — sáng mượt từng từ (Enhanced LRC) │
│  • Đốm sáng & dải ánh sáng trượt thẳng dọc đường dẫn + Tự ẩn HUD Zen Mode    │
└──────────────────────────────────────────────────────────────────────────────┘
```

### Mô hình dữ liệu mở rộng

- **`LyricWord`**: `{ text: string; startTime: number; endTime: number }` — đơn vị thời gian cho từng từ trong định dạng Enhanced LRC (`<mm:ss.xx>`).
- **`LyricBubble` (Mở rộng)**: Bổ sung trường tùy chọn `words?: LyricWord[]` bên cạnh `startTime`, `endTime`, `text` để sân khấu tự động kích hoạt chế độ tô sáng từng từ khi có dữ liệu Enhanced LRC.
- **`ExternalMediaPacket`**: `{ title, artist, album?, duration, position, state: 'playing' | 'paused' | 'stopped', thumbnail?, rawLyrics?, source: 'smtc' | 'ws_bridge' }` — cấu trúc dữ liệu chuẩn dùng chung cho cả Wallpaper Engine SMTC và Local WebSocket Bridge.
- **`InterpolatedClockState`**: `{ basePosition: number; receivedAtMs: number; isPlaying: boolean; playbackRate: number }` — cập nhật qua `useRef` để tính `interpolatedTime` ở 60fps không gây re-render React.
- **`BridgeConfig` (lưu trong `localStorage`)**: `{ enabled: boolean; url: string }` (mặc định `ws://127.0.0.1:8973`).

### Ánh xạ Tương tác & Chuyển đổi Trạng thái

- **Tự động kích hoạt trong Wallpaper Engine**: Ngay khi khởi chạy, nếu phát hiện `window.wallpaperRegisterMediaPropertiesListener`, ứng dụng tự chuyển sang trạng thái nghe SMTC + nhận phổ âm thanh WASAPI (128 kênh stereo tách thành `bass`, `mid`, `treble`, `beatPulse`) mà không cần người dùng bấm gì thêm.
- **Kết nối Local WebSocket Bridge**: Khi người dùng bật công tắc Bridge trong tab *Wallpaper Engine*, client mở kết nối WebSocket tới địa chỉ đã cấu hình, hiển thị trạng thái thực (`Đang kết nối` / `Đã kết nối` / `Chờ tín hiệu bridge`), tự động kích hoạt quy trình 3 tầng tìm lời ngay khi nhận được bài hát mới và cập nhật đồng hồ nội suy khi nhận gói `position`.
- **Nút giả lập SMTC + Enhanced LRC**: Chạy bản demo Enhanced LRC từng từ kết hợp phát xung `position` cách quãng 1 giây (y hệt hành vi Windows SMTC) để kiểm chứng đồng hồ nội suy chạy mượt 60fps và hiệu ứng sáng từng chữ trên sân khấu.
- **Xuất gói cài đặt cục bộ**: Các nút tải `project.json`, `lumilyric-bridge.mjs` và `lumilyric-browser.user.js` tạo tệp văn bản hoàn chỉnh qua `Blob` tải thẳng về máy kèm hướng dẫn sử dụng ngắn gọn 3 bước ngay trong tab.
