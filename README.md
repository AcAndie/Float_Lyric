# Float Lyric — Native Windows Floating Lyrics Overlay (Rust + Direct2D)

> **~2.28 MiB single `.exe`** · **~20–35 MB RAM (WARP low-RAM mode)** · **0% CPU when paused** · **Zero Electron / Zero WebView2 / Zero .NET Runtime**

Ứng dụng hiển thị lời bài hát & phụ đề nổi theo thời gian thực ở một góc màn hình Windows, viết thuần **Rust + Direct2D / DirectWrite / DirectComposition + Windows SMTC**, tối ưu đặc biệt cho cả máy yếu CPU/iGPU lẫn màn hình tần số quét cao 60/120/144/165Hz.

<!-- Thêm ảnh/GIF demo của bạn tại đây, ví dụ:
![Float Lyric Demo](docs/demo.gif)
-->

---

## Điểm nổi bật (Highlights)

- **Siêu nhẹ & Mượt chuẩn VSync (0% CPU khi dừng nhạc)**:
  - Chuyển nóng ngay trong Popup Extension giữa **Tiết kiệm RAM (CPU/WARP ~60 FPS — không nạp driver iGPU, chỉ ~20–35 MB RAM)** và **GPU phần cứng (60/120/144/165Hz · ~0.3% CPU)**. *(Lưu ý: chuyển ngược từ GPU phần cứng sang WARP dừng dựng hình GPU ngay lập tức; để Windows giải phóng hoàn toàn DLL driver GPU khỏi RAM cần mở lại app.)*
  - Đồng bộ nhịp quét màn hình qua **`DCompositionWaitForCompositorClock`** (tự fallback **`DwmFlush`** và tự chống vòng lặp bận khi khóa máy / tắt màn hình), ngủ trên `Condvar` (**0% CPU**) khi tạm dừng, tự mờ ẩn khi dừng nhạc, giới hạn trần texture Direct2D (6 MB) và tự `Trim()` GPU khi nghỉ.
  - Tự phục hồi sau Sleep / Hibernate (`WM_POWERBROADCAST` tự đánh thức SMTC), thay đổi màn hình (`WM_DISPLAYCHANGE` tự cập nhật DPI & hít lại góc ghim) hoặc mất GPU device (`DXGI_ERROR_DEVICE_REMOVED`/`RESET`/`HUNG`/`DRIVER_INTERNAL_ERROR`, hỗ trợ Feature Level 11.0/10.1/10.0), hỗ trợ DPI đa màn hình, Single-Instance Guard.

- **3 Chế độ hiển thị lời + Song ngữ đầy đủ**:
  - **Bắn chữ nghệ thuật (Kinetic 3-Zone — Mặc định)**: Từng từ trôi lên bằng động học tích phân vận tốc đơn điệu, quả cầu cực quang chạm vào chữ mới bung trọng âm theo nhịp hát, giải va chạm 2D (tính cả góc xoay AABB) không đè chữ/không cắt mép, kèm dải phụ đề dịch / phiên âm (font chuyên biệt) ở đáy khung khi bật Song ngữ.
  - **Cuộn câu êm (Soft Scroll 3 dòng kiểu Apple Music)**: Trôi dọc mượt bằng lò xo giảm chấn độc lập FPS, tự giãn khoảng cách cho dòng dịch / phiên âm và 3 chấm thở nhạc dạo.
  - **Karaoke 2 dòng gọn**: Tô sáng từng từ chính xác trên nhiều dòng (hỗ trợ cả chữ RTL như Ả Rập / Do Thái qua `bidiLevel`) nhờ `IDWriteTextLayout::HitTestTextRange`, kèm dòng dịch hoặc câu kế tiếp.

- **Đồng bộ nhạc toàn Windows + Tự căn nhịp Âm thanh DSP (0% AI) + YouTube CC + Remix Sync**:
  - **Windows SMTC (Event-driven)**: Tự động bắt mọi trình phát nhạc (Spotify, Apple Music, YouTube trên Chrome/Edge/Brave/Opera/Vivaldi, Zing MP3, SoundCloud, VLC, PotPlayer, foobar2000...), hỗ trợ `playbackRate`, ghim / bỏ qua từng ứng dụng.
  - **Động cơ Đồng bộ Âm thanh Thuần DSP (Zero-AI, WASAPI Process Loopback)**:
    - Tự động thu âm thanh riêng biệt từ chính trình phát nhạc (không dùng micro, không gửi dữ liệu ra ngoài), lọc giọng hát bằng FFT + 3-bin Log SuperFlux để tự khóa lệch intro MV (tới ±30s), giữ nhịp khi gặp DJ drop / nhạc dạo, và **tự học timestamp từng từ + lan truyền trực tiếp sang các câu điệp khúc lặp lại** cho file LRC cấp câu (lưu cache cục bộ `%APPDATA%\FloatLyric\dsp_word_cache\` để không phải học lại khi cache đã đầy đủ). Có thể bật/tắt nhanh trong Popup Extension.
    - **Nhịp điệu & nhấn nhá theo giọng nói** (Giao diện) dùng DSP cục bộ để ước lượng lực nhấn, cao độ, nhịp âm tiết và khoảng nghỉ cho cả ba kiểu hiển thị, kể cả YouTube CC. Không tải mô hình và không chỉnh thời gian phụ đề. Khi bật, ứng dụng vẫn phân tích âm thanh dù đã có cache. Windows thu theo cây tiến trình nên âm thanh từ tab khác trong cùng trình duyệt có thể ảnh hưởng hiệu ứng. Tắt Audio DSP trong Cài đặt để ngừng thu.
  - **Động cơ Tự căn nhịp YouTube CC & Đồng thuận đa nguồn (`Auto-Sync`)**:
    - **[Project 2.5](docs/README.md)** kiểm tra độ khớp giữa lời và phụ đề theo từng chapter. Khi gặp bản remix khác cấu trúc, **Hybrid CC** dùng thời gian video, giữ chữ online ở câu ghép chắc và hiện phụ đề ở phần còn lại. **CC theo video** nghĩa là toàn bộ chữ đến từ phụ đề. Chỉ số P90 đo sai số so với CC, không đo trực tiếp giọng hát.
    - **Tự căn CC** yêu cầu kiểm tra lại. Chỉnh tay và tệp LRC cục bộ được ưu tiên. Tắt tự căn CC để trở về bản online khi chưa chỉnh tay. Nếu DSP báo nghi ngờ lệch, ứng dụng tạm ngừng học mốc từng từ. Thử lại khi có phụ đề tốt hơn.
    - Dùng phụ đề YouTube CC / Auto-ASR làm mốc căn nhịp tự động: ước lượng độ lệch intro MV, tốc độ tuyến tính (RANSAC tempo warp cho Speed Up / Slowed), tự tách đoạn thoại dài giữa MV (piecewise unit-rate), forced-alignment cho lời thuần (`Plain`), và đồng thuận chéo giữa nhiều nguồn lời.
    - Cho phép chuyển nhanh 1-click giữa tối đa **5 ứng viên nguồn lời** ngay trên popup Extension khi một nguồn không khớp ý muốn.
  - **Động cơ Đồng bộ Remix / Speed Up / Slowed**:
    - Tự phân loại bản Remix / Vinahouse / Speed Up / Slowed / Nightcore / Live / Cover (không nhận nhầm tên nghệ sĩ như `DJ Snake`, `DJ Khaled`) và tách cache riêng khỏi bản gốc.
    - Tự ước lượng tốc độ lời (`lyric_rate`) cho **Speed Up / Slowed / Nightcore** (`0.55–1.85x`), mở rộng bù trễ **±60 giây**.
    - **Tap-to-Sync (`Ctrl+Alt+T`) & Neo câu theo đoạn**: Bấm đúng lúc ca sĩ vào hát hoặc bấm trực tiếp câu đang hát trên popup để vượt qua DJ drop / cắt verse / lặp điệp khúc, tự giải tốc độ 2 điểm, và **lưu thành file `.lrc` cố định** (tách riêng theo `video_id` trên YouTube để không tràn sang Spotify).

- **Chrome / Edge Companion Extension (`youtube-extension/`) — Giao diện 3 Tab**:
  - **3 Tab trực quan (`Nhạc` · `Giao diện` · `Cài đặt`)** kết nối qua cầu nối cục bộ `127.0.0.1:18973` đã gia cố bảo mật (chặn DNS Rebinding qua kiểm tra `Host`, từ chối `Transfer-Encoding`/header trùng lặp/UTF-8 hỏng, kiểm tra chặt `Origin` extension kết hợp ghim Origin theo phiên cho `/diagnostics` và mọi thao tác ghi/xóa file trên `/control` — tương thích hoàn toàn với `Load unpacked`):
    - **Bắt YouTube & YouTube Music CC từng từ (`tOffsetMs`)**, bỏ qua quảng cáo (kể cả bumper <5s & quảng cáo Shorts `ytd-ad-slot-renderer`), hỗ trợ YouTube Shorts (`#shorts-player`), và **tự động kết nối / nâng cấp nóng trên tab YouTube đã mở sẵn** không cần F5.
    - **Tự đọc List nhạc mô tả / Chapters / Content ID**: Với video Nonstop / Vinahouse / Lofi Mix / Full Album có mốc giờ (kể cả định dạng khoảng `00:00 - 03:45` và phút 3 chữ số `102:15`), extension tự đổi bài, tính vị trí tương đối và tìm lời cho từng bài (hoặc bấm chọn 1-click để tua video & nạp lời).
    - **Chỉnh App trực tiếp**: Bù trễ `±60s`, tốc độ Remix `0.55–1.85x`, neo câu, chọn ứng viên lời, chọn màu tự do (`#RRGGBB`), đổi chế độ, cỡ chữ, độ mờ nền, bật/tắt nguồn lời, chạy thử và xuất báo lỗi nhanh (hỗ trợ đầy đủ bàn phím `:focus-visible` & ARIA tabs).

- **Hệ thống Nguồn lời Đa tầng (Progressive Race) & Thứ tự Ưu tiên**:
  - **Ưu tiên 0 (Gán tay cố định)**: Kéo thả trực tiếp file **`.lrc` / `.ttml` / `.yrc` / `.krc` / `.txt`** (giới hạn an toàn 2 MB, đọc trực tiếp chống TOCTOU) vào khung lời — lưu cố định tại `%APPDATA%\FloatLyric\overrides` (tách riêng theo `video_id` trên YouTube).
  - **Với bài hát thông thường**:
    1. **Cache ổ đĩa thông minh**: Phân biệt thời lượng bài, tập nguồn đang bật (và `video_id` cho video dài/mơ hồ), không lưu cache âm tính khi gặp lỗi tạm thời HTTP 429/403/5xx; tự dọn rác nền lúc khởi động và định kỳ mỗi 6 giờ (`lrc_cache` 90 ngày / tối đa 800 tệp, `resolve_cache` 30 ngày / tối đa 600 tệp).
    2. **Chuẩn hóa Metadata & Catalog**: Kết hợp Content ID + iTunes / Deezer để gỡ nhiễu tiêu đề YouTube / Vietsub / CJK trước khi tìm lời.
    3. **Progressive Race đa tầng + Đồng thuận đa nguồn**:
       - **AMLL TTML DB (CC0)** — **Word-level từng chữ** (quét streaming từ đĩa ~0 MB RAM, tự nạp nền lúc khởi động, tìm tiếng Việt không dấu & lọc `xml:lang`).
       - **LRCLIB** — Kho cộng đồng (Exact & Smart Search song song 2 chiều, LRC theo dòng / plain).
       - **NetEase Cloud Music** — **YRC từng chữ** + bản dịch `tlyric` / phiên âm `romalrc`.
       - **Kugou Music** — **KRC từng chữ** (giải mã XOR+zlib) + bản dịch / phiên âm `[language:]`.
       - **QQ Music** — **LRC theo dòng + bản dịch**.
    4. **YouTube CC (Mốc căn nhịp ngầm & Dự phòng cuối)**: Với bài hát, YouTube CC được giữ ngầm để tự căn nhịp & chấm điểm ứng viên, và hiển thị trực tiếp ở những đoạn không tìm thấy lời online phù hợp. *(Với video nói chuyện / podcast không phải nhạc, YouTube CC được hiển thị ngay ở Tầng 1.)*

- **Trải nghiệm Overlay, Tray Menu gọn nhẹ & Hỗ trợ**:
  - Khóa xuyên chuột & ẩn 100% khung viền (`Ctrl+Alt+L`), tự làm mờ nhẹ khi rê chuột qua để dễ bấm nội dung phía sau.
  - Tray Menu chuột phải gọn nhẹ chỉ giữ thao tác nhanh thường dùng (khóa/ẩn, phát/dừng, chạy thử, 3 chế độ hiển thị, 4 góc ghim, bù trễ nhanh, Tap-Sync, chọn/chặn nguồn nhạc SMTC) — toàn bộ tùy chỉnh chi tiết nằm gọn trong Popup Extension.
  - Chặn tràn màn hình & hít góc từ tính đa màn hình (co giãn theo DPI), tự ẩn hoàn toàn cửa sổ khi Fullscreen trên đúng màn hình chứa overlay (Game Exclusive D3D lẫn Borderless / xem phim toàn màn hình, phân biệt chuẩn với cửa sổ maximize khi bật Auto-Hide Taskbar), ẩn khỏi OBS/Zoom/Meet (`SetWindowDisplayAffinity`), khởi động cùng Windows.
  - **Chế độ Chạy thử (Showcase)** cho phép xem thử hiệu ứng ngay cả khi chưa phát nhạc; nút **Copy báo lỗi** trong tab `Cài đặt` gom nhanh trạng thái đồng bộ & log gần nhất đã tự động che thông tin nhạy cảm (URL credentials, query token, Bearer).

---

## Kiểm tra Cập nhật & Minh bạch Quyền riêng tư

- **Không thu thập dữ liệu / Không cần API key AI**: Ứng dụng chỉ kết nối trực tiếp tới các nguồn lời công khai bạn bật (AMLL, LRCLIB, NetEase, Kugou, QQ Music) và catalog iTunes / Deezer để chuẩn hóa tên bài hát.
- **Kiểm tra phiên bản nhẹ từ GitHub Releases *(Có thể tắt)***: Mặc định sau khi mở app 4 giây, ứng dụng gửi 1 yêu cầu nhẹ tới `https://api.github.com/repos/AcAndie/Float_Lyric/releases/latest` để báo khi có phiên bản mới (không tự tải hay ghi đè tệp thực thi). Bạn có thể **tắt hoàn toàn** kiểm tra tự động trong tab `Cài đặt` → *"Tự kiểm tra cập nhật khi mở app"*, hoặc bấm *"Mở trang tải (GitHub)"* để tải thủ công kèm kiểm tra `SHA256SUMS.txt`.

---

## Phím tắt toàn cục (Global Hotkeys)

| Phím tắt | Chức năng |
|---|---|
| `Ctrl + Alt + L` | Khóa xuyên chuột & ẩn khung / Mở khóa chỉnh vị trí |
| `Ctrl + Alt + H` | Hiện / Ẩn khung lời nhạc |
| `Ctrl + Alt + [` / `]` | Lùi / Sớm lời ±0.10s |
| `Ctrl + Alt + T` | Tap-to-Sync (Neo câu đầu / Neo nhịp Remix ngay tại giây hiện tại) |

---

## Cách dùng nhanh (Quick Start)

**Phiên bản v0.6.0 · Extension 1.7.0:** xem [ghi chú phiên bản](docs/releases/v0.6.0.md). Sau khi chạy `scripts/package-release.ps1`, mở `float-lyric.exe` ngay ở thư mục gốc dự án (bản sao đúng hash của release). Gửi người thử file `dist/FloatLyric-v0.6.0-win64.zip`, không cần gửi repo hoặc thư mục `native/target`. Giải nén đầy đủ để exe và `youtube-extension/` nằm cùng cấp.

1. Tải gói `FloatLyric-v*-win64.zip` (hoặc `float-lyric.exe`) từ [Releases](../../releases) và giải nén vào một thư mục cố định có quyền ghi (VD: `D:\FloatLyric\`), sau đó chạy **`float-lyric.exe`**.
   > **Lưu ý Windows SmartScreen**: Vì file `.exe` mã nguồn mở chưa ký chứng chỉ số thương mại, Windows có thể hiện cảnh báo *Windows protected your PC* ở lần chạy đầu — chọn **More info → Run anyway** (hoặc tự biên dịch trực tiếp từ mã nguồn bên dưới).
2. *(Khuyên dùng cho YouTube / YouTube Music / Chỉnh App trực quan)* Cài Extension cho Chrome / Edge:
   - Mở `chrome://extensions` (hoặc `edge://extensions`)
   - Bật **Developer mode (Chế độ dành cho nhà phát triển)**
   - Chọn **Load unpacked (Tải tiện ích đã giải nén)** → trỏ vào thư mục `youtube-extension/`.

### Góp ý thử nghiệm

1. Khi gặp lỗi (hoặc đoạn hoạt động tốt), mở popup → **Ghi nhận góp ý** ngay tại thời điểm đó. Không cần chờ mở trang nhập liệu rồi mới chụp mốc.
2. Chọn loại phản hồi, mô tả sai lệch, kỳ vọng và lần nghe đầu/nghe lại; chọn **Lưu nhận xét** hoặc **Lưu & copy báo cáo**. Có thể mở link kèm mốc để xem lại.
3. Mở **Đã lưu** → **Copy tất cả** để gom các nhận xét đã lưu. Dữ liệu chỉ nằm trong trình duyệt, không tự gửi; xem trước nội dung rồi dán gửi cho tác giả. Xóa từng ghi nhận khi không cần nữa. Không xóa dữ liệu extension trước khi copy báo cáo.
4. Sau khi cập nhật extension, Reload trong trang quản lý tiện ích; nếu tab cũ chưa lấy được mốc, tải lại tab YouTube. Nút **Copy chẩn đoán (log)** trong Cài đặt là chức năng nâng cao riêng, cần xem nội dung trước khi chia sẻ.

[Thiết kế và kiểm chứng](docs/superpowers/plans/2027-01-02-tester-feedback.md).

---

## Biên dịch & Kiểm thử từ mã nguồn (Build from Source)

Yêu cầu: Rust toolchain (`stable-x86_64-pc-windows-msvc`) và Visual Studio Build Tools (C++).

```powershell
# Chạy toàn bộ unit test (182 tests)
cargo test --manifest-path native/Cargo.toml

# Kiểm tra Clippy nghiêm ngặt (khớp CI)
cargo clippy --manifest-path native/Cargo.toml --all-targets -- -D warnings

# Build bản release gọn nhẹ (~2.28 MiB, LTO + strip)
cargo build --release --manifest-path native/Cargo.toml

# Hoặc build + đóng gói ZIP + SHA256SUMS.txt sẵn sàng phát hành
powershell -ExecutionPolicy Bypass -File scripts/package-release.ps1
```

---

## Giấy phép (License)

Phát hành theo giấy phép **[MIT License](LICENSE)** — **Copyright (c) 2026 AcAndie**.  
Bạn được tự do sử dụng, chỉnh sửa và phân phối lại (vui lòng giữ thông báo bản quyền / credit tác giả). Phần mềm được cung cấp nguyên trạng (**"AS IS"**) và tác giả không chịu trách nhiệm bảo hành hay bất kỳ rủi ro nào phát sinh trong quá trình sử dụng.
