# Nghiên cứu đồng bộ lời · 2027-01-01

- [lyric-align](https://github.com/ijuinryukichi/lyric-align) dùng chữ chuẩn và thời gian ASR, để trống khi ghép thiếu chắc chắn. Float Lyric có CC nên có thể giữ cue thay vì tạo thời gian.
- [ALASS](https://docs.rs/alass-core/latest/src/alass_core/lib.rs.html) phạt tách đoạn. Áp dụng nguyên lý, không sao chép hệ số.
- [FFsubsync](https://github.com/smacke/ffsubsync/blob/master/ffsubsync/aligners.py) tương quan hoạt động tiếng nói. Nhạc có trống và nhạc cụ nên chỉ dùng để kiểm chứng.
- [Fincord](https://github.com/Bananz0/fincord-lyrics-studio) so ứng viên với transcript trước khi căn. Dùng CC sẵn có thay cho pipeline tách vocal.
- [Reliable Partial Music Synchronization](https://www.audiolabs-erlangen.de/content/05_fau/professor/00_mueller/03_publications/2009_EwertMuellerDannenberg_ReliableAlignments_AMR.pdf) đánh giá đồng thuận cục bộ.
- [JumpDTW](https://drops.dagstuhl.de/storage/02dagstuhl-follow-ups/dfu-vol003/DFU.Vol3.11041.1/DFU.Vol3.11041.1.pdf#page=13) cho phép nhảy giữa khối nhạc. Hoãn vì cần xử lý nhiều giả thuyết thứ tự.
- [BetterLyrics](https://betterlyrics.github.io/docs/FAQ/lyrics-display.html) phân biệt offset và jitter. [Pear Desktop](https://github.com/pear-devs/pear-desktop/discussions/2333) dùng thời lượng. Tránh ngưỡng tuyệt đối trên remix.
Kế thừa M1 margin và hysteresis, M2 DP và cache, Project 1 reset session, Project 2 telemetry. Đây là cơ sở thiết kế, không phải benchmark.

[Plan và tiến độ](../plans/2027-01-01-project2.5-adaptive-alignment.md)
