# Prompt Deep Research — các vấn đề còn khó sau retest R2b

Mốc `c6ba916`, working tree P3/R2b. Gửi từng prompt riêng cho Gemini Pro; kèm [audit](../investigations/2027-01-01-adaptive-pacing-audit.md), [retest](../investigations/2027-01-01-field-test-six-cases.md), [spec P3](../specs/2027-01-01-project3-adaptive-pacing-design.md) và đoạn mã liên quan nếu cần. Không gửi lời bài hát, audio, log người dùng nguyên bản, credential hay toàn bộ dữ liệu riêng. Yêu cầu nguồn gốc rõ ràng và link trực tiếp; không phân tích bản nhạc có bản quyền cụ thể hoặc tải nội dung thật. Mục tiêu là giải thuật nhẹ, có thể kiểm chứng bằng fixture tự tạo.

## 1. Bản speedup lặp dài: period, phase, tempo

```text
Bạn là kỹ sư DSP/time-alignment. Hãy Deep Research một thuật toán nhẹ chạy local trên Windows/Rust cho Float Lyric. Có WASAPI loopback, chuỗi đặc trưng vocal/onset/pitch/energy và lyric timeline nguồn một lần. Video có thể là một bản speedup lặp hơn 1 giờ. Chưa biết chu kỳ P, pha bắt đầu, rate lyric và phần intro/outro khác nhau. Không được lấy thời lượng toàn video để suy ra speedup, không đổi playbackRate của YouTube, không tự modulo thời lượng studio khi chưa xác minh.

So sánh tự tương quan đặc trưng, audio fingerprint nhẹ, phát hiện recurrence/diagonal trong self-similarity, và mốc CC hoặc người dùng khi có. Tìm các dự án mã nguồn mở/bài báo và giải thuật đã dùng thật, nêu license, đường dẫn file/function phù hợp, độ phức tạp thời gian/RAM, thời gian thu dữ liệu trước khi xác định được period, vấn đề seek ngay giữa video, half/double-period, chorus giả, fade, đoạn không lặp và compilation. Chỉ dùng dữ liệu âm thanh giả lập hoặc public-domain phù hợp cho ví dụ; không lấy nhạc thật. Đề xuất MVP có confidence/fail-safe, cách tách phase/rate/offset và cache theo video+version; pseudocode Rust, cấu trúc dữ liệu, trạng thái và guard. Mục tiêu sai số chấp nhận được kiểu CC, CPU/RAM thấp; không thêm model lớn hoặc server. Đề xuất fixture và ngưỡng nghiệm thu có lý do, phân biệt giới hạn không thể giải quyết nếu thiếu bằng chứng. Không tự nhận là đã kiểm thử repo này.
```

## 2. Tìm đúng lời và ghép chữ online với CC

```text
Bạn là kỹ sư information retrieval và sequence alignment. Nghiên cứu thiết kế cho app lyrics Rust native: truy vấn song/artist/version qua metadata YouTube, catalog, các nguồn lời được phép dùng; nguồn timed/word-level hoặc plain; CC YouTube có thể sai chữ, bỏ mất câu, chỉ có [Music], hoặc sai ngôn ngữ. Mục tiêu giữ chữ từ nguồn canonical đã xác minh, dùng CC làm mốc timing khi đáng tin cậy, không mất đoạn khi CC thưa; phân biệt đúng bài, đúng phiên bản thực sự và timeline khớp. Tên nghệ sĩ có ft., alias, reupload, Japanese vocal với title Latin; Content ID có thể chỉ nhạc nền khác cùng nghệ sĩ; tên named remixer phải được giữ.

Tìm kiến trúc/thuật toán thực tế của open-source lyrics/subtitle alignment và tài liệu API chính thức, license và điều kiện sử dụng. Không yêu cầu thu thập lời bài hát có bản quyền hoặc vượt hạn chế API. So sánh candidate generation, alias/script normalization, title/artist/duration scoring, rank plain theo body, corpus token alignment edit distance/windowed DP, monotonic anchors, repeat-aware matching, confidence calibration và fail-safe khi nguồn mơ hồ. Đề xuất khối nhỏ có thể lắp vào resolver/provider race và Hybrid CC hiện tại, không tái thiết toàn app. Cho pseudocode/fixture text tự tạo, các ca false positive/false negative, WER/CER, coverage, timing median/P90, cache miss khi provider outage, phương án giữ câu gốc khi CC sai. Đề xuất thứ tự triển khai và đo chi phí; nói rõ khi nào không thể sửa chữ hoặc đồng bộ khi không có nguồn phù hợp.
```

## 3. DSP false lock và nhấn nhá

```text
Bạn là kỹ sư DSP prosody và đồng bộ karaoke. Nghiên cứu cách một app Rust chạy local phân biệt vocal onset, stress/energy, pitch change, speech vs singing, nhịp nhanh/chậm, và nhạc nền mạnh. Đã có WASAPI capture, VocalFrame khoảng 50Hz, timeline lyric/CC và rolling-window offset search với margin. Tình huống DSP có thể khóa offset vài giây nhưng chữ lệch đoạn; khi đúng lời vẫn chưa thể hiện nhấn nhá rõ. Mục tiêu không dùng ASR/model lớn, giữ timing đã được xác minh, chỉ sửa lớp timing/stress khi confidence đủ, không rung UI hoặc cache timing sai.

Tìm các thuật toán và implementation mã nguồn mở thực tế với citation/link, chi phí CPU/RAM. So sánh confidence qua nhiều cửa sổ độc lập, hysteresis, reject peak mơ hồ, vocal-vs-beat features, robust local tempo/stress estimation và cách map tín hiệu vào animation (visual gain tách timing). Đề xuất một MVP bảo thủ, fake audio feature fixtures nhanh/chậm/ngắt/beat mạnh/chorus, A/B test so với baseline, sai số median/P90, false lock rate và false accent rate; chỉ ra khi nào nên giữ nguyên và khi nào cần manual correction. Không tải nhạc có bản quyền để minh họa, không đề xuất ngưỡng thiếu bằng chứng hoặc trói vào một video cụ thể.
```

Trả kết quả thành Markdown có nguồn kiểm chứng, giả định, phương án tối giản, giới hạn, bảng so sánh, pseudocode, bộ test. Ưu tiên prompt 1, rồi prompt 2; prompt 3 sau khi đã xác minh source/timeline. Kết quả nghiên cứu chưa phải test đã chạy.

Liên kết [plan P3](../plans/2027-01-01-project3-adaptive-pacing.md) · [plan P2.5](../plans/2027-01-01-project2.5-adaptive-alignment.md) · [retest](../investigations/2027-01-01-field-test-six-cases.md).
