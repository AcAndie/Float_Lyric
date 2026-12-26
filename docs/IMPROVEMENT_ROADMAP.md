# LumiLyric — Nghiên Cứu & Lộ Trình Các Hướng Cải Thiện

> **Phạm vi đánh giá**: Kiểm toán toàn bộ kiến trúc hiện tại của **LumiLyric** (Frontend 60fps, bộ giải mã LRC, tầng đối khớp LRCLIB, Wallpaper Engine SMTC/WASAPI, Local WebSocket Bridge, AI Transcribe/Live Capture, và Backend Express).
> **Mục tiêu**: Xác định các điểm nghẽn kỹ thuật đang tồn tại trong mã nguồn và đề xuất các hướng nâng cấp giá trị cao nhất về **độ chính xác đồng bộ**, **hiệu năng nền desktop**, **trải nghiệm thị giác** và **hệ sinh thái Wallpaper Engine**.

---

## 1. Tóm tắt các vấn đề & điểm nghẽn đang tồn tại trong mã nguồn

Qua rà soát trực tiếp toàn bộ mã nguồn, có **8 phát hiện quan trọng** cần ưu tiên xử lý sớm:

| # | Hạng mục | Vị trí hiện tại | Hiện trạng & Tác động thực tế |
|---|---|---|---|
| 1 | **Layout Thrashing 60fps & Quá tải DOM** | `src/components/LyricBubbleStage.tsx` | Mount cùng lúc toàn bộ từ của cả bài hát (400–800 `<button>` DOM) và đọc `node.offsetWidth`/`offsetHeight` ngay trong vòng lặp `requestAnimationFrame` sau khi gán style → gây *forced synchronous reflow* liên tục 60 lần/giây, tăng tải CPU/GPU khi chạy nền. |
| 2 | **Nền cực quang bị ngắt kết nối** | `src/components/AuroraCanvas.tsx` & `src/App.tsx` | `AuroraCanvas` (sao, 3 dải lụa cực quang phản ứng FFT, đốm sáng bay) đã xây dựng sẵn nhưng chưa được gắn vào `App.tsx`. Chưa có công tắc chuyển đổi giữa **Trong suốt (Overlay)**, **Nền Cực Quang**, và **Ảnh bìa mờ động**. |
| 3 | **Bỏ qua thẻ `[offset]` & chưa hỗ trợ CJK / Song ngữ** | `src/utils/lrcParser.ts` | Dòng 120 bỏ qua toàn bộ header `[offset:±ms]` có sẵn trong file `.lrc`; tách từ theo `\s+` làm hỏng tiếng Nhật/Trung; 2 dòng cùng timestamp (lời gốc + dịch/romaji) bị đẩy ra đè lên nhau. |
| 4 | **Chấm điểm LRCLIB chưa so khớp tên & chưa lọc Remix/Karaoke** | `src/services/lyricsMatcher.ts` & `server.ts` | Chỉ chấm điểm theo `hasSynced` và `duration`, chưa kiểm tra độ tương đồng tên bài/nghệ sĩ và chưa phạt các bản `Instrumental / Karaoke / Slowed / Nightcore / Acoustic`. |
| 5 | **Thiếu bộ nhớ đệm bền vững & mất offset khi đổi bài** | `src/services/lyricsMatcher.ts` & `src/App.tsx` | Cache LRCLIB chỉ nằm trên RAM (mất khi tải lại). `handleSelectTrack` luôn reset `syncOffsetMs: 0`, không nhớ độ bù trễ người dùng đã tinh chỉnh cho từng bài. |
| 6 | **Bỏ lỡ màu động từ ảnh bìa & thiếu thuộc tính Wallpaper Engine** | `src/services/wallpaperEngineBridge.ts` & `wallpaperExportKit.ts` | Đã khai báo `primaryColor`/`secondaryColor` từ `wallpaperRegisterMediaThumbnailListener` nhưng chưa sử dụng. `project.json` chưa xuất cấu hình cỡ chữ, chế độ nền, kiểu hiển thị và URL Local Bridge. |
| 7 | **AI tách lời file cục bộ bị lệch mốc ở đoạn nhạc dạo** | `server.ts` (`/api/lyrics/transcribe`) | Bước 1 tách chữ thuần, bước 2 để `gemini-helium` **ước lượng lại timestamp chỉ từ text + tổng thời lượng** (không nghe âm thanh) → dễ trượt mạnh khi bài có intro dài hoặc gian tấu. Chưa cho chỉnh/xuất file `.lrc`. |
| 8 | **Build Wallpaper Engine & `ScriptProcessorNode` lỗi thời** | `vite.config.ts` & `src/audio/liveAudioBridge.ts` | `vite.config.ts` chưa có `base: './'` (dễ lỗi 404 asset khi mở cục bộ trong Wallpaper Engine); `liveAudioBridge.ts` dùng `ScriptProcessorNode` (deprecated, chạy trên main thread) dễ gây khựng khung hình. |

---

## 2. Bảy hướng cải thiện trọng tâm

### Hướng 1 — Hiệu năng 60fps & Tiết kiệm tài nguyên cho Hình Nền Động (Ưu tiên P0)

Một ứng dụng chạy liên tục như hình nền desktop (Wallpaper Engine / cửa sổ overlay) phải duy trì mức CPU/GPU cực thấp.

1. **Cửa sổ hóa DOM (Sliding Window Virtualization)**:
   - Thay vì render toàn bộ 500–800 nút DOM cho cả bài hát, chỉ mount một cửa sổ khoảng **30–40 từ** quanh `effectiveTime` (ví dụ: từ `effectiveTime - 7s` đến `effectiveTime + 2s`), hoặc tái sử dụng một **Object Pool** cố định 45 phần tử DOM.
2. **Xóa triệt để Layout Thrashing**:
   - Không đọc `node.offsetWidth`/`offsetHeight` trong vòng lặp `requestAnimationFrame`.
   - Đo kích thước 1 lần khi từ được mount/đổi font bằng `ResizeObserver` (hoặc lưu trong `Map<id, { w, h }>`), hoặc căn giữa bằng CSS (`transform: translate(-50%, -50%)` tách lớp wrapper).
3. **Tối ưu Canvas 2D & Tạm dừng thông minh**:
   - Tiền xử lý bảng màu `AURORA_PALETTES` thành `{ r, g, b }` thay vì gọi `.replace(/0\.\d+\)/, ...)` (RegEx) hàng trăm lần mỗi giây trong vòng lặp vẽ hạt/tia sáng.
   - Dừng/giảm tốc `requestAnimationFrame` (FPS throttling xuống 15–30fps hoặc pause hẳn) khi `document.hidden === true`, khi nhạc đang `PAUSED`, hoặc khi toàn bộ chữ đã bay hết khỏi màn hình.
4. **Chuyển `LiveAudioBridge` sang `AudioWorkletNode`**:
   - Thay `ScriptProcessorNode` bằng `AudioWorkletProcessor` chạy trên Audio Thread riêng để việc downsample 16kHz PCM không bao giờ làm rớt khung hình UI.

---

### Hướng 2 — Trải nghiệm Thị giác & Chế độ Hiển thị Đa Phong Cách (Ưu tiên P1)

Hiện tại LumiLyric chỉ có duy nhất kiểu *bắn từng từ ngẫu nhiên lên nền trong suốt*. Mở rộng thành các chế độ có thể chuyển ngay trong `ThemePopover` hoặc sidebar Wallpaper Engine:

1. **Ba chế độ nền linh hoạt (Background Mode)**:
   - **Overlay Trong Suốt**: Giữ nguyên cơ chế trong suốt hoàn toàn để chồng lên desktop/ứng dụng khác.
   - **Cực Quang Phản Ứng Nhạc**: Bật lại `AuroraCanvas` với sóng cực quang nhảy theo bass/mid/treble từ WASAPI/AnalyserNode.
   - **Màu Động Theo Bìa Album (Adaptive Album Aura)**: Lấy trực tiếp `primaryColor` / `secondaryColor` từ Wallpaper Engine `wallpaperRegisterMediaThumbnailListener` (hoặc trích màu bằng canvas từ `thumbnailUrl` khi chạy qua WebSocket Bridge/YouTube) để tự động pha bảng màu ánh sáng & cực quang hợp tông từng bài hát.
2. **Ba chế độ trình diễn lời (Stage Layout Preset)**:
   - **Kinetic Burst (Hiện tại)**: Từng từ bắn từ đáy lên và trôi dần ra xa theo chiều sâu.
   - **Karaoke Dòng Thẳng (Apple Music / Enhanced Line)**: Hiển thị 3–5 câu liền mạch không khung (câu trước mờ, câu đang hát sáng mượt từng chữ theo mốc `<mm:ss.xx>`, câu sau chờ nhịp), giải quyết hoàn toàn vấn đề khó đọc với nhạc rap/nhanh.
   - **Minimalist Dock / Corner Ticker**: Dải lời gọn ở cạnh dưới/góc màn hình phù hợp khi làm việc hoặc chơi game toàn màn hình.
3. **Hiển thị lời Song ngữ & Phiên âm (Dual-Line Lyrics)**:
   - Khi bài hát tiếng Anh/Nhật/Hàn có dòng dịch tiếng Việt hoặc Romaji đi kèm (cùng mốc thời gian hoặc bật dịch nhanh bằng AI), hiển thị dòng phụ nhỏ, mờ nhẹ ngay dưới câu chính.
4. **Cải thiện khả năng đọc trên mọi nền (Contrast Protection)**:
   - Bổ sung thanh trượt điều chỉnh độ đậm viền bóng chữ (`textStroke` / shadow halo) và tùy chọn phông chữ (Sans hiện đại, Serif lãng mạn, Mono tối giản).

---

### Hướng 3 — Nâng cấp Bộ Giải Mã LRC & Đối Khớp Lời Thông Minh (Ưu tiên P0/P1)

1. **Nâng cấp `lrcParser.ts`**:
   - **Đọc & áp dụng thẻ `[offset:±ms]`** từ đầu file `.lrc` tự động vào mốc thời gian.
   - **Hỗ trợ tách từ đa ngôn ngữ (CJK & Tiếng Việt)**: Sử dụng `Intl.Segmenter` chuẩn trình duyệt (`new Intl.Segmenter(lang, { granularity: 'word' })`) thay cho `split(/\s+/)` để tách chính xác tiếng Nhật, Trung, Hàn, Thái lẫn tiếng Việt.
   - **Gộp dòng trùng timestamp**: Tự động nhận diện 2 dòng có cùng `[mm:ss.xx]` (sai số `< 50ms`) thành `primaryText` + `secondaryText` (bản dịch / romaji) thay vì tạo 2 dòng đè lên nhau.
   - **Nhận diện đoạn nhạc dạo / gian tấu (Instrumental Break)**: Khi khoảng trống giữa 2 câu `> 8 giây`, hiển thị nhịp chấm sáng nhỏ đếm ngược (breathing dots) để người dùng biết lời sắp quay lại thay vì màn hình trống trơn.
2. **Nâng cấp thuật toán chấm điểm & đa nguồn lời (`lyricsMatcher.ts`)**:
   - Bổ sung chấm điểm tương đồng chuỗi (Normalized Token Similarity) giữa `(title, artist)` gốc và kết quả LRCLIB.
   - Tự động phát hiện và phạt điểm các bản sai phiên bản (`Live`, `Acoustic`, `Remix`, `Slowed`, `Sped Up`, `Instrumental`, `Karaoke`) nếu tiêu đề bài đang phát không chứa từ khóa tương ứng.
   - **Chuỗi nguồn lời đa tầng (Multi-Provider Fallback)**:
     ```text
     0. Local IndexedDB Cache / Bridge Direct Lyrics (.lrc cạnh file)
     1. LRCLIB (/api/get exact -> cleaned + duration ≤ 2s -> fuzzy scored)
     2. Nguồn dự phòng (VD: NetEase / QQ / Kugou cho nhạc châu Á & V-Pop, hoặc Musixmatch/SimpMusic API cộng đồng)
     3. Fallback Plain Lyrics + Ước lượng thông minh / Gợi ý AI tách lời
     ```
3. **Bộ nhớ đệm bền vững & Nhớ Offset từng bài**:
   - Lưu lời đã khớp vào **IndexedDB** (hoặc LRU cache tối đa 200 bài) kèm bản đồ `trackSignature -> syncOffsetMs` để lần sau mở lại bài đó là hiện ngay tức thì trong `< 5ms` và giữ đúng độ bù trễ đã căn.

---

### Hướng 4 — Hoàn thiện Hệ Sinh Thái Wallpaper Engine & Local Bridge (Ưu tiên P1)

1. **Nâng cấp Userscript (`lumilyric-browser.user.js`) thành bản v2 ổn định**:
   - **Chống nhảy bài khi YouTube phát quảng cáo**: Kiểm tra `.ad-showing` trên `#movie_player` để tạm ngưng gửi metadata/position trong lúc đang chạy ads.
   - **Ưu tiên Tab đang phát (Multi-tab Arbitration)**: Chỉ đẩy gói tin định kỳ khi `state === 'playing'` hoặc ngay tại sự kiện `play`, `pause`, `seeked`, `ended` (event-driven thay vì spam mỗi 250ms cả khi pause).
   - **Bắt thời gian Spotify Web tốt hơn**: Khi không đọc được `<audio>` do DRM, đọc trực tiếp DOM `[data-testid="playback-position"]` và `[data-testid="playback-duration"]` kèm tên bài/ca sĩ từ thanh Now Playing.
   - Hỗ trợ thêm **Zing MP3, NhacCuaTui, Apple Music Web, Bilibili, Twitch/Kick**.
2. **Nâng cấp `lumilyric-bridge.mjs` thành Windows Companion thực thụ**:
   - Bổ sung tùy chọn **đọc trực tiếp Windows SMTC** (qua module PowerShell/WinRT hoặc binary phụ trợ gọn nhẹ) để người dùng dùng LumiLyric trên trình duyệt Chrome/Edge vẫn tự bắt được Spotify Desktop, Apple Music Windows, Foobar2000, VLC mà không cần mở Wallpaper Engine.
   - **Tương thích giao thức WebNowPlaying Redux (cổng 8974) & Spicetify**: Hỗ trợ parse định dạng gói tin phổ biến sẵn có của cộng đồng.
   - **Quét thư mục nhạc offline thông minh**: Ngoài đọc file `.lrc` cùng tên cạnh `audioPath`, hỗ trợ cấu hình thêm thư mục lời `LUMILYRIC_LRC_DIR` để tra cứu theo tên `Artist - Title.lrc`.
3. **Đóng gói chuẩn Wallpaper Engine (`dist/` standalone)**:
   - Thêm cấu hình build riêng (ví dụ `VITE_WALLPAPER_BUILD=true` đặt `base: './'`) để xuất thư mục chạy trực tiếp trên Wallpaper Engine không lỗi đường dẫn.
   - Đồng bộ toàn bộ tùy chọn (`backgroundMode`, `layoutMode`, `bubbleScale`, `autoHideHud`, `bridgeEnabled`, `bridgeUrl`, `adaptiveAlbumColor`) vào `project.json` và `wallpaperPropertyListener`.
   - Thêm nút **"Tải trọn bộ Wallpaper Engine (.zip)"** hoặc hướng dẫn cài đặt trực quan từng bước có kiểm tra trạng thái kết nối (Health Check) ngay trong Drawer.

---

### Hướng 5 — Nâng cấp Pipeline AI Tách Lời & Căn Chỉnh Thời Gian (Ưu tiên P2)

1. **Nâng độ chính xác timestamp của `/api/lyrics/transcribe`**:
   - Thay vì tách text rồi nhờ model text đoán giờ mù quáng, xử lý theo 2 hướng:
     - **Nén/chuyển đổi audio phía client** (downsample xuống mono 16kHz MP3/WAV nhẹ) trước khi gửi lên server → tăng giới hạn bài hát hỗ trợ từ ~3 phút lên 8–10 phút mà vẫn nhẹ băng thông.
     - **Đưa trực tiếp audio kèm yêu cầu mốc thời gian theo từng câu/nhịp** (hoặc cắt đoạn theo năng lượng giọng hát / VAD trước khi gửi) để mốc thời gian bám sát giọng hát thực tế thay vì trượt theo intro/outro.
2. **Trình Chỉnh Sửa & Xuất `.lrc` (LRC Editor & Tap-to-Sync)**:
   - Cho phép người dùng sau khi AI tách lời (hoặc dán lời thô) có thể **nhấn phím `Space`/`Enter` gõ nhịp (Tap-to-Sync)** để căn lại timestamp từng câu trong 1 lần nghe.
   - Nút **Tải xuống file `.lrc` / Enhanced `.lrc`** để lưu dùng lại mãi mãi trên máy hoặc chia sẻ lên LRCLIB.
3. **Nhận diện bài hát nhanh cho chế độ Live Capture (Tab/Mic)**:
   - Bổ sung bước nhận diện bài hát từ vài giây âm thanh đầu tiên (Audio Recognition / tìm tên bài từ đoạn lời vừa nghe được) → tự chuyển sang lời đồng bộ chuẩn từ LRCLIB thay vì phụ thuộc hoàn toàn vào live speech-to-text vốn dễ bị trễ 1–2s và sai chữ khi nhạc nền lớn.

---

### Hướng 6 — Tinh gọn Kiến Trúc, Ổn định Server & Kiểm thử Tự động (Ưu tiên P1/P2)

1. **Tái cấu trúc `src/App.tsx` (hiện 1.205 dòng)**:
   - Tách logic thành các module độc lập, dễ bảo trì và kiểm thử:
     - `src/hooks/useMediaClock.ts`: Vòng lặp 60fps, nội suy clock, seek/play/pause thống nhất.
     - `src/hooks/useExternalMedia.ts`: Xử lý gói SMTC + WebSocket Bridge + kích hoạt 3-tier matcher.
     - `src/hooks/useAudioReactivity.ts`: Tổng hợp FFT từ WASAPI, AnalyserNode (Web Audio), và synthetic fallback.
     - `src/hooks/useLiveCapture.ts`: Quản lý luồng thu Tab/Mic và hàng đợi live bubbles.
2. **Gia cố độ tin cậy cho `server.ts`**:
   - Thêm `AbortSignal.timeout(8000)` cho mọi cuộc gọi `fetch` ra LRCLIB/oEmbed để tránh treo request.
   - Bổ sung bộ đệm server-side (in-memory TTL cache 15 phút) cho `/api/lyrics/match` và `/api/resolve-link` để tránh bị LRCLIB giới hạn tần suất (rate-limit).
   - Giới hạn tốc độ gọi API (rate limiter cơ bản) cho `/api/lyrics/transcribe` và giới hạn số phiên `/ws/live` đồng thời + timeout tự đóng phiên nhàn rỗi.
   - Bọc xử lý lỗi an toàn khi parse JSON từ Gemini response.
3. **Bộ Unit Test tự động (`node:test`)**:
   - Viết test kiểm chứng các hàm lõi thuần túy:
     - `lrcParser.ts`: `[offset]`, Enhanced LRC `<mm:ss.xx>`, nhiều timestamp trên cùng dòng `[00:10.00][01:20.00]`, CJK, song ngữ.
     - `InterpolatedMediaClock`: nội suy 60fps, xử lý drift `> 0.35s`, micro-correction `0.08–0.35s`, đóng băng khi `paused`/`stopped`.
     - `cleanMediaMetadata` & `pickBestCandidate`: lọc rác YouTube/Spotify, ưu tiên đúng thời lượng, loại bản remix/live sai lệch.
     - `normalizeBridgePayload`: chuẩn hóa `positionMs`, `progress_ms`, `isPlaying`, `state`, `rawLyrics`.

---

### Hướng 7 — Cải thiện Trải nghiệm Người dùng (UX Polish & Accessibility) (Ưu tiên P2/P3)

1. **Phím tắt nâng cao & Điều khiển nhanh**:
   - Phím `[` / `]` để tinh chỉnh `syncOffsetMs` nhanh ±100ms ngay khi đang nghe mà không cần mở HUD.
   - Phím `M` tắt/bật tiếng, `L` chuyển nhanh kiểu hiển thị lời (Burst / Karaoke Line / Minimal), `B` chuyển nền (Trong suốt / Cực quang / Ảnh bìa).
2. **Lịch sử nghe & Danh sách yêu thích cục bộ**:
   - Lưu 15–20 bài gần nhất (tên bài, nguồn, file LRC đã chọn, offset đã chỉnh) để mở lại nhanh chỉ với 1 chạm.
3. **Tích hợp YouTube mượt hơn**:
   - Hiện `YouTubeMiniPlayer` tự ẩn theo `hudVisible`, tuy nhiên cần lưu ý chính sách hiển thị iframe của YouTube và thêm cảnh báo rõ nếu video bị chủ sở hữu chặn nhúng (`onError` mã `101`/`150` trong YT Player API — hiện chưa bắt sự kiện `onError`!).
4. **Hỗ trợ PWA / Cửa sổ nổi Desktop**:
   - Bổ sung Web App Manifest để người dùng có thể cài LumiLyric dưới dạng cửa sổ ứng dụng độc lập (không thanh địa chỉ trình duyệt) khi không dùng Wallpaper Engine.

---

## 3. Ma trận Ưu tiên & Lộ trình Triển khai Đề xuất

### Giai đoạn 1 — Nền tảng Ổn định & Hiệu năng (Quick Wins, Tác động cao nhất)
- [ ] Tối ưu `LyricBubbleStage`: Sliding-window DOM + loại bỏ `offsetWidth`/`offsetHeight` trong `rAF` + tiền phân tích RGB + pause `rAF` khi ẩn/dừng.
- [ ] Nâng cấp `lrcParser.ts`: Hỗ trợ `[offset:±ms]`, `Intl.Segmenter` cho CJK, gộp dòng song ngữ trùng mốc thời gian.
- [ ] Nâng cấp `lyricsMatcher.ts`: Chấm điểm tương đồng tiêu đề/nghệ sĩ, lọc Remix/Karaoke, lưu cache bền vững (IndexedDB) + lưu `syncOffsetMs` theo từng bài.
- [ ] Thêm bộ unit test cho `lrcParser`, `InterpolatedMediaClock`, `lyricsMatcher`, `normalizeBridgePayload`.

### Giai đoạn 2 — Nâng tầm Thị giác & Hình Nền Động
- [ ] Kết nối lại `AuroraCanvas` với 3 chế độ nền: **Overlay Trong Suốt** / **Cực Quang FFT** / **Màu Động Ảnh Bìa** (dùng `primaryColor`/`secondaryColor` từ SMTC & ảnh bìa).
- [ ] Thêm chế độ trình diễn lời **Karaoke Dòng Thẳng Sáng Từng Từ (Enhanced Line)** song song với chế độ **Kinetic Burst** hiện tại.
- [ ] Bổ sung hiệu ứng chờ nhạc dạo (Instrumental Breathing Dots) khi khoảng nghỉ `> 8s`.

### Giai đoạn 3 — Hoàn thiện Hệ Sinh Thái Wallpaper Engine & Bridge
- [ ] Nâng cấp Userscript v2 (chặn quảng cáo YouTube, ưu tiên tab đang phát, hỗ trợ Spotify Web DOM fallback, Zing MP3 / NCT / Apple Music Web).
- [ ] Nâng cấp `lumilyric-bridge.mjs` hỗ trợ giao thức WebNowPlaying, thư mục `.lrc` tùy chỉnh và đọc trực tiếp Windows SMTC.
- [ ] Cập nhật `project.json` + `wallpaperPropertyListener` đầy đủ thuộc tính và cấu hình build `base: './'` cho Wallpaper Engine standalone.

### Giai đoạn 4 — AI Thông minh & Công cụ Biên tập LRC
- [ ] Chuyển `LiveAudioBridge` sang `AudioWorkletNode`.
- [ ] Cải thiện độ chính xác timestamp AI tách lời (nén audio client + căn mốc trực tiếp trên tín hiệu âm thanh).
- [ ] Thêm công cụ **Chỉnh sửa, Gõ nhịp (Tap-to-Sync) & Xuất file `.lrc`** ngay trong ứng dụng.
- [ ] Tái cấu trúc `App.tsx` thành các custom hooks và gia cố timeout/cache/rate-limit trên `server.ts`.

---

## 4. Gợi ý bước tiếp theo

Nếu bạn muốn bắt đầu triển khai ngay, đề xuất chọn một trong 3 gói gọn sau:
1. **Gói A (Hiệu năng + Chuẩn xác đồng bộ)**: Thực hiện toàn bộ **Giai đoạn 1** (fix layout thrashing 60fps, `[offset]`/CJK/song ngữ, cache IndexedDB + nhớ offset từng bài, lọc chấm điểm LRCLIB).
2. **Gói B (Thị giác + Đẹp mắt ngay)**: Thực hiện **Giai đoạn 2** (chuyển đổi 3 chế độ nền Trong suốt / Cực quang / Màu ảnh bìa động + 2 kiểu hiển thị lời Kinetic Burst / Karaoke Dòng Thẳng sáng từng chữ).
3. **Gói C (Dùng thật trên Windows / Wallpaper Engine)**: Thực hiện **Giai đoạn 3** (Userscript v2 chống ads YouTube & bắt Spotify Web chuẩn, Bridge hỗ trợ WebNowPlaying/SMTC, xuất gói Wallpaper Engine chuẩn `base: './'`).
