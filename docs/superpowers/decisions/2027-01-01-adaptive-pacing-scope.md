# ADR — Project 3: Adaptive Pacing thay cho Tier 2 model

2027-01-01 · Phạm vi được người dùng đồng tình: ưu tiên nhịp nhanh/chậm, nhấn nhá và ổn định tương tự trải nghiệm phụ đề, sai số chấp nhận được thay vì đòi alignment âm vị. Thiết kế chi tiết và ngưỡng còn đề xuất; chưa triển khai. Mốc mã `c6ba916`.

[Mục lục](../../README.md) · [Plan](../plans/2027-01-01-project3-adaptive-pacing.md) · [Thiết kế](../specs/2027-01-01-project3-adaptive-pacing-design.md) · [Điều tra mã](../investigations/2027-01-01-adaptive-pacing-audit.md) · [Preflight cũ](../plans/2027-01-01-project3-preflight.md) · [Nghiên cứu](../research/2027-01-01-project3-related-projects.md).

## Lựa chọn

- Giữ nguyên chỉ hiệu ứng Prosody: rẻ và ổn định, nhưng không giải quyết kích hoạt từ nhanh/chậm khi timing nội suy sai.
- **Chọn nối tiếp DSP/CC đang có:** phân quyền timing, tận dụng cue/offset, lịch trọng số, DP hậu nghiệm và cache; chỉ bổ sung chỉnh nhịp có giới hạn khi nghe lần đầu nếu đo thấy hiệu quả. Không thêm capture, model, dependency, đồng hồ, renderer riêng.
- Forced alignment local/CTC (preflight trước): có thể cung cấp đối chiếu âm vị khi đủ dữ liệu và model phù hợp, nhưng tăng footprint, latency, phạm vi ngôn ngữ và bảo trì. Hoãn, không đặt làm dependency. Chỉ mở lại nếu kết quả thực tế chứng minh DSP không đạt mục tiêu và người dùng đồng ý.

## Hệ quả

Không cam kết khớp từng âm tiết hoặc biết chữ nào đang hát khi chỉ có plain lyric. Ưu tiên không làm tệ timing đáng tin và không sync sai bản. CC/manual/override sở hữu timeline/offset khi có thẩm quyền; P3 chỉ được điều chỉnh vùng word-timing suy ra trong biên. Prosody tiếp tục biểu đạt nhấn, âm lượng, pitch; không được kéo clock. Chỉ một worker và một lịch từ chung cho ba renderer.

Kết thúc khi baseline + fixture và test nghe thực tế đạt yêu cầu trong [plan](../plans/2027-01-01-project3-adaptive-pacing.md). Không mở rộng sang model, phiên âm, nhận dạng tự do, sửa lyric provider hay tái thiết renderer nếu chưa có bằng chứng nhu cầu.

Cập nhật triển khai (2027-01-01): xem [báo cáo kiểm chứng Project 3](../reports/2027-01-01-project3-verification.md) để phân biệt phần đã sửa/test tự động với phần nghiệm thu còn thiếu.

Bằng chứng mới: [điều tra 6 ca](../investigations/2027-01-01-field-test-six-cases.md). Giữ quyết định DSP-first, chưa mở B/model; xử lý mất coverage/nguồn chữ/rate trước, prosody riêng. Các đề xuất Gemini chưa được kiểm chứng runtime.

## Bổ sung quyết định — phối hợp Hybrid CC và DSP (2027-01-02)

**Trạng thái:** hướng thiết kế được người dùng đồng ý ghi lại; chưa triển khai, chưa chốt ngưỡng, chưa nghiệm thu. HEAD `c6ba916`, working tree chứa các thay đổi P3/R2b đã ghi trong [report](../reports/2027-01-01-project3-verification.md). Đây là làm rõ quyền ở P3.2–3.5, không mở dự án/model mới.

Ý tưởng người dùng: khi timestamp hai nguồn gần nhau thì giữ ổn định; khi khác nhau, muốn ưu tiên DSP về timing và ưu tiên Hybrid CC về nội dung. Lựa chọn kỹ thuật: ưu tiên DSP **có điều kiện**, vì DSP chỉ quan sát vocal/onset/energy/pitch, không biết chính xác từ đang hát; đồng thuận làm tăng bằng chứng nhưng không chứng minh hai nguồn đúng. Không chọn một nguồn theo nhãn hoặc ghi đè mù khi chênh lệch lớn.

- Text authority: giữ văn bản từ nguồn lời chuẩn nếu danh tính/phiên bản và đối chiếu CC đủ tin cậy; CC là nguồn fallback tại vùng chưa khớp. DSP không tạo, sửa hoặc chọn chữ.
- Macro/Meso: Hybrid CC đã xác minh/manual giữ quyền timeline, rate, offset và biên câu; DSP cung cấp bằng chứng timing, không tự thay map đã có chủ quyền. Xung đột lớn phải quay về kiểm chứng danh tính, occurrence và map (R2/R3), không tự nhảy sang câu khác. Khi không có map CC đáng tin, dùng chế độ DSP alignment hiện có với guard.
- Micro: timing từng từ xác minh/chỉnh tay được bảo vệ; chỉ timing suy ra trong câu có biên xác minh mới đủ điều kiện để DSP đề xuất. Dùng provenance theo câu/từ rõ ràng; không suy quyền từ nhãn Hybrid, Fallback hoặc số cue. DP hậu nghiệm và cache exact trước; giữ B (hiệu chỉnh lần phát đầu) hoãn cho tới khi A chưa đủ và có số đo. Chỉ một writer commit, kiểm generation, seek epoch, line identity, biên, monotonicity, hàng xóm, confidence; fail closed và rollback lịch gốc khi mất bằng chứng. Prosody chỉ tác động visual, không kéo clock.
- Khi hai timing gần nhau: giữ lịch ổn định, không cần chỉnh để tối đa hóa độ khớp giả. Nếu lệch cục bộ và DSP có bằng chứng độc lập đủ mạnh: cho phép proposal trong biên đã xác minh; nếu tín hiệu yếu hoặc xung đột lớn: giữ lịch đáng tin hiện hành, kiểm lại map/câu/phiên bản, không ghi cache sai. Các mức 150/500 ms và 80% từ minh họa trong trao đổi **không phải** ngưỡng production; chốt sau baseline/test. Không đồng nhất confidence DSP với xác suất đúng từ.

Phương án cân nhắc: giữ guard Hybrid toàn bài (an toàn nhưng bỏ lỡ nhịp suy ra); luôn ưu tiên DSP (dễ false lock/ghi đè mốc đúng); blend hai timestamp vô điều kiện (trộn hai sai số, có thể double warp); **chọn phân quyền + proposal có cổng** nhằm tái sử dụng các module hiện có. Không thêm ASR/CTC, capture, clock hoặc model. Các tài liệu người dùng gửi `Kiến Trúc Đồng Bộ Lyrics.docx` và `DSP Đồng Bộ Float Lyric.docx` có phần mở đầu ủng hộ tách thẩm quyền/fail-safe; mới đối chiếu phần mở đầu, chưa audit toàn bộ hay xác nhận mô phỏng thực địa.

Kiểm chứng trước khi bật: fixture mixed Hybrid (WordOffsets bảo vệ, cue-only suy ra đủ điều kiện, fallback/mơ hồ giữ nguyên); hai nguồn đồng thuận, lệch nhỏ với DSP đáng tin, lệch lớn và false onset; seek/đổi nguồn/drift/OFF rollback; replay exact, không double-warp, không đổi từ đã active; đo median/P90 và coverage theo lịch đối chứng, nghe 3 renderer, CPU/RAM/GPU. [Plan](../plans/2027-01-01-project3-adaptive-pacing.md) · [Spec](../specs/2027-01-01-project3-adaptive-pacing-design.md) · [Audit](../investigations/2027-01-01-adaptive-pacing-audit.md) · [Retest](../investigations/2027-01-01-field-test-six-cases.md) · [Report](../reports/2027-01-01-project3-verification.md).


## ADR bổ sung — A+ bước 1 (2027-01-02, HEAD c6ba916, working tree)

Sau [nghiên cứu Gemini nhận lại](../research/2027-01-02-adaptive-pacing-deep-research.md#kết-quả-nhận-lại--2027-01-02), chọn thay đổi tối thiểu có fixture: ưu tiên gần đều âm tiết tiếng Việt có dấu nhận diện được, giữ trọng số dấu câu, giữ parser/learner Anh/CJK cũ vì thiếu bộ đối chứng rộng; DP hậu nghiệm dùng prior bỏ khoảng nghỉ nội bộ đã xác nhận, hành lang tối đa 750 ms / 35% span, Huber log-gap, abstain khi peak quá dày hoặc <80% onset nội bộ có peak (không tính anchor đầu). Ngưỡng là giả định thử nghiệm, không phải chuẩn âm học. Giữ virtual node, confidence >=0.62 và các guard state hiện hành. Đổi namespace key cache thành pacing-a1, không đổi schema v3, không xóa file cache/offset người dùng. Không thay clock, renderer, CC thật, Hybrid, manual, prosody. Có thể rollback về bản trước; cache cũ vẫn nằm riêng.

Phương án giữ DP nguyên: 2 nhóm chuyển nhịp có P90 xấu đi; phương án DP ép đủ mọi peak: dễ shift chỉ số. A+ không làm chuyển nhịp đó đúng hơn nhưng từ chối cache sai trên fixture. C tạm hoãn tới khi nghe cold play có lỗi pause/sustain cụ thể và kiểm thử đủ; B không triển khai MVP. F0 bonus và prior các ngôn ngữ khác chờ đo. [Plan](../plans/2027-01-01-project3-adaptive-pacing.md) · [Spec](../specs/2027-01-01-project3-adaptive-pacing-design.md) · [Audit](../investigations/2027-01-01-adaptive-pacing-audit.md) · [Report số đo và giới hạn](../reports/2027-01-01-project3-verification.md).

- [Đối chiếu sau v0.6.0 và kế hoạch sửa lỗi trước khi nghiệm thu P3](../plans/2027-01-02-stabilization.md).
