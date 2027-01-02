# Thiết kế đề xuất — Adaptive Lyric Pacing

2027-01-01 · Dựa trên `c6ba916`. Chưa phải thiết kế đã triển khai. [Mục lục](../../README.md) · [Plan](../plans/2027-01-01-project3-adaptive-pacing.md) · [Điều tra](../investigations/2027-01-01-adaptive-pacing-audit.md) · [Quyết định](../decisions/2027-01-01-adaptive-pacing-scope.md) · [P2.5](2027-01-01-project2.5-adaptive-alignment-design.md).

## 1. Mục tiêu và nguyên tắc

Phụ đề YouTube là chuẩn trải nghiệm người dùng, không phải một con số sai số đã được YouTube cam kết. Cần nhận ra chỗ rap nhanh, hát chậm/ngân, ngắt/nghỉ và diễn đạt có nhấn, không cần nhận dạng chính xác âm vị. Chữ, bản dịch, thứ tự câu, track/chapter và nguồn không đổi. Khi không đủ bằng chứng giữ nguyên trước đó. Không dự đoán nội dung hoặc chữa sai bản bằng chỉnh nhịp.

```text
MediaClock → map đã xác minh / CC / DSP fallback → effective_lyric_time
                          ↓
                 line boundaries + word baseline
                          ↓
WASAPI VocalFrame → tín hiệu onset/vocal → Pacing (chỉ vùng suy ra)
                          ↓                 ↓
                     DP hậu nghiệm → lịch bubble hợp lệ (một lịch chung)
                          ↓                 ↓
                     cache exact     Kinetic / Karaoke / Scroll

VocalFrame → ProsodyTracker → stress/pitch/energy → hiệu ứng hình ảnh
```

Phân biệt ba nghĩa: (1) tốc độ playback/độ lệch remix là P2.5/clock; (2) phân bố onset/duration trong câu là Adaptive Pacing; (3) chuyển động/kích thước/nhấn là Prosody. Không nhân đồng thời clock, pace và tốc độ render. `ensure_pacer` chỉ là pacer vẽ khung, không liên quan tốc độ lời.

## 2. Quyền sửa theo nguồn (MVP bảo thủ)

| Nguồn | Clock và line | Word timing | Prosody |
|---|---|---|---|
| Manual override/map tay | Giữ tuyệt đối | Không P3 sửa | Hiệu ứng nếu bật |
| CC có offset thật, Enhanced LRC, TTML/KRC/QRC có timing | Giữ nguyên | Không sửa timing nguồn | Hiệu ứng nếu bật |
| Hybrid: câu/vùng có offset thật hoặc hỗn hợp/không rõ | Identity miền video | Giữ nguyên cả câu trong MVP | Hiệu ứng nếu bật |
| Hybrid: cue-only đã xác minh là hoàn toàn nội suy | Identity, không live lock/hold | Có thể học/điều tiết trong câu, sau test provenance | Độc lập nếu bật |
| LRC thường, map đã được xác minh/aligner khóa, không cảnh báo drift | Giữ clock hiện hành | Cho phép learner/pace có giới hạn | Độc lập nếu bật |
| LRC chưa lock, drift nghi ngờ | Giữ fallback hiện tại/đánh giá 2.5 | Không thêm update | Hiệu ứng nếu bật |
| Plain chưa được CC nâng cấp, live DOM / direct captions | Fallback hiện có, không clock mới | Không P3 retime | Hiệu ứng nếu bật |

Giữ logic CC grace và source arbitration. Câu yếu dựa trên **nguồn timing** thực tế, không dựa chỉ `LineTimingSource::Fallback` (nguồn chữ). Đầu tiên một bit/mask eligibility cho mỗi câu là đủ; không thiết kế metadata mỗi âm vị; giữ nguyên cả câu mixed để tránh phá mốc. Mask tính ở khâu parse/alignment, đi theo đúng session+timeline; tách điều kiện cache/learner theo eligible lines. Không tự coi ASR cue có ranh giới exact theo từ. Nếu không xác định được nguồn thật thì skip. Với Hybrid online đủ điều kiện dùng `WordLearnOnly` (không emit LockUpdated/PauseGate). Giữ nguyên guard `ext_has_captions`: cờ này thuộc full timed CC trực tiếp, không phải Hybrid online; không retime direct CC/live trong MVP.

## 3. Hai tầng triển khai, dừng khi đủ

### A — Tận dụng những gì đã có

1. Baseline là lịch dùng hiện tại, giữ line start/end, các mốc segment được bảo vệ. LRC thường đã có cap span tự nhiên; line end không phải onset độc lập thật, bảo thủ dùng làm trần ban đầu. Nếu nhiều ballad chậm fail do cap, điều tra riêng, không mở rộng end một cách mù quáng. Tính `syllables / usable_span`, và nhịp tương đối so với chính bài; không ép mọi câu nhanh/chậm về một tempo toàn bài. So sánh trọng số parser với trọng số learner (Việt, Latin, CJK, dấu ngắt); chỉ đồng nhất phần nội suy thực sự có cải thiện đo được.
2. Tái sử dụng `SyllableWordLearner` và DP đã hoàn tất câu. Dùng vocal-prob-weighted flux, peak khoảng cách và vocal end; chấp nhận khi confidence cải thiện đủ. Không truyền template chorus như kết quả quan sát; ưu tiên cache exact theo phiên bản, timeline/eligible mask/content identity. Cold lock/replay, rollback drift/OFF phải được test trước khi dùng với Hybrid. Không persist proposal online chưa xác thực. Giữ cache giới hạn/prune hiện có.
3. Writer ứng viên chỉ sửa chính slice eligible. Validate hết trước khi commit; không mutate từ câu trước/sau, không sửa protected timing, không vượt biên, không bỏ/dồn/đảo từ, giữ word id. Dùng timing baseline nguồn để rollback (Hybrid phải khôi phục Hybrid, không parse lại LRC). Học DP có thể cập nhật cache cho lần sau; không đổi trạng thái từ đã phát ở UI hiện tại. Nếu cần, áp dụng exact learned schedule ở replay/seek boundary an toàn, không render cache invalidate toàn bài liên tục.

### B — Điều chỉnh cục bộ lần phát đầu (chỉ nếu A chưa đủ)

Đây là phần duy nhất thực sự mới, không bắt buộc model. Dùng `VocalFrame` đã có trên capture worker, không dùng `ProsodySnapshot` làm detector (onset_pulse là envelope hiệu ứng, không phải timestamp đáng tin). Ý tưởng spike tối thiểu:

- So onset density từ cực đại vocal-weighted flux trong cửa sổ ngắn với mật độ âm tiết dự kiến của phần lịch hiện tại. Điểm onset chỉ là **bằng chứng tốc độ**, không phải gán mỗi peak = một từ. Vocal xác suất thấp, nhạc dạo, sustained note/vibrato, quá ít peak hoặc drift/hold/seek: không update. Trung bình câu và onset spacing phải đồng thuận trước khi chỉnh, không bắt buộc phát thêm peak do trống/nhạc nền.
- Khi nhanh hơn rõ ràng, đề xuất kéo các onset **tương lai** gần lại; khi chậm/ngân có đủ bằng chứng, giãn khoảng giữa các onset tương lai. Không quay lại từ đang/đã active, không kéo câu kế tiếp. Example synthetic: trong câu 0–3s, baseline onset `[0, .5, 1, 1.5, 2, 2.5]`; sau khi đã phát hai từ đầu, có bằng chứng cụm nhanh tiếp theo và khoảng chậm cuối, proposal `[0, .5, .85, 1.30, 2.10, 2.55]`. End vẫn 3s. Đây là minh họa không phải dự báo độ chính xác.
- Công thức thử đơn giản: `ratio = recent_onset_density / expected_syllable_density`; `spacing_candidate = baseline_spacing / bounded_ratio`, rồi blend nhẹ với baseline và phân phối lại **phần chưa phát** trong biên. Nếu không đủ chỗ hoặc phải dịch quá ngưỡng, reject; không bù sai bằng nén phần cuối quá mức. Tích lũy theo baseline bất biến, không cộng dồn mỗi tick. Không bắt kịp một từ bằng đoán điểm âm tiết sau khi đã phát.
- Tham số spike (giả định, cần tuning dữ liệu): cửa sổ khoảng 0,6–1,2s; chỉ khi đủ vài onset độc lập và vocal rõ; đánh giá tối đa 5–10Hz, hysteresis, thay đổi mỗi onset tương lai tối đa khoảng 150–250ms so baseline. Một update có giới hạn; reject nếu mất monotonic hoặc min duration. Không cần PID/DTW mới, inference hay hiệu chỉnh từng frame. Nếu bằng chứng không còn, dừng proposal; giữ từ đã active và quay phần chưa active về baseline an toàn. Trường hợp nghe chậm không có căn cứ thì fail closed, không tự hold.
- Dùng một event bounded latest-only theo line + session/seek epoch + timeline identity (không gửi mỗi frame, không thêm capture). State validate lại trên receive, bias/hold/lock transition reject hoặc reset. Không thay đổi `effective_lyric_time`/map/duration/playback_rate, không double-convert playback rate. Prosody ON/OFF chỉ đổi hình ảnh, master Audio DSP OFF dừng Pacing và khôi phục lịch được phép. Không thêm công tắc UI trước khi spike; có A/B flag nội bộ để đo và rollback.

Kinetic có lead window và motion theo id; preview đã xuất hiện có thể vẫn dịch tự nhiên, nhưng không reset/dựng lại hoặc phát impact 2 lần khi proposal đổi onset. Giữ prefix active và freeze khoảng sát hiện tại; nghiệm thu Kinetic cùng Karaoke. Nếu lookahead khiến đề xuất hữu dụng không còn hoặc gây rung, dừng B, không chế ra clock/renderer riêng. Scroll không cần đổi line timing; chỉ hưởng stress/nhấn và nội dung đã đúng. DP hậu nghiệm vẫn là đường kiểm chứng/cải thiện replay.

## 4. Tiêu chí kiểm chứng

Tự động: regression 205 test, Clippy nghiêm, release; fixture kiểm nguồn/câu bảo vệ, writer atomically reject, mixed CC, audio lock + cache replay, drift + toggle rollback, chorus tempo khác, seek stale proposal, chapter/track/CC switch, pause/hold/mute/buffering, playback rate 0,8x/1,6x và monotonic activation giữa renderer. Synthetic giả lập cụm onset nhanh rồi chậm/đều/ngân/noise/trống; không đánh đồng peak với word. Mỗi proposal phải bị chặn nếu sai scope, sau seek hoặc exceed cap; không thêm frame-rate worker loop.

Thủ công: hoàn tất test P2.5 trước; so A/B cùng đoạn người dùng cung cấp hoặc audio gốc được phép. Chọn mẫu có timing line đáng tin: tiếng Việt/Anh/CJK nếu có, rap, ballad, đoạn hát đều, nhạc dạo, chorus khác tốc độ, CC cue-only/offset; nghe 3 mode, lần đầu vs replay. Đánh dấu mốc nghe độc lập, đo onset tuyệt đối median/P90 trước-sau, coverage, tỉ lệ cập nhật làm tệ, lỗi chuyển câu, jump/rung, CPU/RAM/GPU. Không lưu lời, PCM hoặc log nguyên bản vào docs. Ngưỡng đề xuất để quyết định chứ chưa đo: median ≤150–250ms, P90 ≤350–500ms trên vùng được phép, hoặc cải thiện rõ so với baseline mà không làm nhóm khác tệ; báo riêng coverage và nhóm nhanh/chậm, cả điều kiện không update. Không yêu cầu chuẩn âm vị; cần xác nhận cảm nhận như phụ đề, không sai nhiều giây. Giữ Fallback tốt nếu A/B không cải thiện, không tự mở rộng ngưỡng. Kiểm footprint release và thời gian worker P95; mục tiêu không đáng kể so baseline, chốt trần số sau khi đo máy thực.

Cập nhật triển khai (2027-01-01): xem [báo cáo kiểm chứng Project 3](../reports/2027-01-01-project3-verification.md) để phân biệt phần đã sửa/test tự động với phần nghiệm thu còn thiếu.

Phản hồi thực địa: [điều tra 6 ca](../investigations/2027-01-01-field-test-six-cases.md) mở lại độ phủ và quyền timing ở P2.5 trước khi giải quyết pacing. Chưa thay đổi đặc tả hoặc ngưỡng P3 trong lượt điều tra.

### Bổ sung quyền phối hợp (2027-01-02, chưa triển khai)

Theo [ADR phối hợp Hybrid CC/DSP](../decisions/2027-01-01-adaptive-pacing-scope.md), không coi chênh lệch giữa hai timestamp là đủ để lựa chọn mù. Hybrid CC giữ text authority khi lời online đã được xác minh, dùng CC fallback khi không khớp; DSP không nhận dạng chữ. Macro/Meso giữ map/câu đã xác minh hoặc chỉnh tay; Micro chỉ mở provenance nội suy đã xác minh biên, không sửa WordOffsets đáng tin. Giữ một writer, DP hậu nghiệm + exact replay trước; B chỉ thử nếu A không đủ. Đồng thuận không cần sửa; đề xuất cục bộ có bằng chứng mới được xét; xung đột lớn quay về kiểm định nguồn/occurrence/map. Ngưỡng minh họa không phải tham số triển khai. [Plan](../plans/2027-01-01-project3-adaptive-pacing.md) · [Audit](../investigations/2027-01-01-adaptive-pacing-audit.md) · [Report](../reports/2027-01-01-project3-verification.md).


## A+ bước 1 — triển khai 2027-01-02

Trong parser LRC thường, và learner eligible hiện có, dùng chung hàm prior Việt: 85% trọng số âm tiết cố định 3.4 + 15% độ dài ký tự chữ/số + bonus dấu ngắt 2.4. Không đổi biên câu; không thay enhanced/CC hoặc nhánh plain khác. Với dòng được nhận diện Việt nhưng chứa CJK, không áp prior này. Không tự phân loại mọi chữ Latin thành tiếng Anh. Dấu ngắt hiếm có thể khác trước; hệ số là heuristic.

Sau câu, learner tìm khoảng quiet nội bộ có vocal_prob <0.28 và energy <0.14 của P90 energy cục bộ; tối thiểu 12 frame (~240ms ở 50Hz), 8 frame vocal trước và sau (prob >=0.55, energy >=0.30 reference), không mất frame (>45ms), tổng gap <=45% span. Prior nội suy trên tổng thời gian không nghỉ rồi chiếu ngược qua gap, giữ anchor/biên. Không cập nhật trước khi hết câu, không suy rằng pause/peak xác nhận chữ cụ thể. DP giữ virtual nodes, Huber trên log duration (delta 0.35), hành lang tối đa 0.75s và 35% span, bỏ nếu peak >1.65 lần số token hoặc <80% interior được khớp; confidence hiện tại vẫn kiểm. Từ cuối phải nằm trong span, không kéo dài ra ngoài. Cache v3 chỉ exact line, key namespace mới pacing-a1.

[Research trả về](../research/2027-01-02-adaptive-pacing-deep-research.md) · [Quyết định](../decisions/2027-01-01-adaptive-pacing-scope.md) · [Plan](../plans/2027-01-01-project3-adaptive-pacing.md) · [Audit](../investigations/2027-01-01-adaptive-pacing-audit.md) · [Report](../reports/2027-01-01-project3-verification.md). Các tham số cần đo thực tế, không đổi quyền Hybrid, không thêm cập nhật causal C/B.

- [Đối chiếu sau v0.6.0 và kế hoạch sửa lỗi trước khi nghiệm thu P3](../plans/2027-01-02-stabilization.md).
