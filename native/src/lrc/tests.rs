use super::*;

#[test]
fn test_lrc_offset_and_enhanced() {
    let lrc = "[offset:+500]\n[00:10.00] <00:10.00> Hello <00:10.80> world";
    let synced = parse_lrc_full(lrc, 30.0);
    assert_eq!(synced.bubbles.len(), 2);
    assert_eq!(synced.lines.len(), 1);
    assert!((synced.bubbles[0].start_time - 9.5).abs() < 0.01);
    assert!((synced.bubbles[1].start_time - 10.3).abs() < 0.01);
}

#[test]
fn test_word_emphasis_stressed_vs_passing() {
    // Quick Vietnamese/English passing connector words shrink gracefully
    let e_passing_vn = compute_word_emphasis("trong", 0.22, 0.50, false);
    let e_passing_en = compute_word_emphasis("the", 0.18, 0.45, false);
    // Held / exclaimed / phrase-final stressed content words grow noticeably bigger
    let e_stressed_vn = compute_word_emphasis("quang!", 0.95, 0.48, true);
    let e_stressed_caps = compute_word_emphasis("LOVE", 0.80, 0.45, true);

    assert!(e_passing_vn < 0.86, "passing VN word should be small, got {e_passing_vn}");
    assert!(e_passing_en < 0.86, "passing EN word should be small, got {e_passing_en}");
    assert!(e_stressed_vn > 1.25, "stressed word should be large, got {e_stressed_vn}");
    assert!(e_stressed_caps > 1.25, "ALL-CAPS held word should be large, got {e_stressed_caps}");
}

#[test]
fn test_lrc_colon_centiseconds_and_single_digit_seconds() {
    assert!((parse_mmss("01:02:34").unwrap() - 62.34).abs() < 0.001);
    assert!((parse_mmss("0:5.50").unwrap() - 5.50).abs() < 0.001);
    assert!((parse_mmss("02:10").unwrap() - 130.0).abs() < 0.001);
    assert!(has_lrc_timestamps("[01:02:34] NetEase colon format"));
}

#[test]
fn test_lrc_bilingual_lines_preserved_without_word_collision() {
    let lrc = "[00:12.00] 夢ならばどれほどよかったでしょう\n[00:12.02] Giá như đó chỉ là một giấc mơ\n[00:18.00] Next line";
    let synced = parse_lrc_full(lrc, 30.0);
    assert_eq!(synced.lines.len(), 2);
    assert_eq!(synced.lines[0].text, "夢ならばどれほどよかったでしょう");
    assert_eq!(
        synced.lines[0].secondary.as_deref(),
        Some("Giá như đó chỉ là một giấc mơ")
    );
    assert!(synced.bubbles.iter().all(|b| b.text != "Giá"));
    assert!(synced.bubbles.len() >= 4);
}

#[test]
fn test_lrc_multiple_timestamps_per_line() {
    let lrc = "[00:10.00][01:10.00] Chorus line";
    let lines = parse_lrc_lines(lrc);
    assert_eq!(lines.len(), 2);
    assert!((lines[0].start_time - 10.0).abs() < 0.01);
    assert!((lines[1].start_time - 70.0).abs() < 0.01);
}

#[test]
fn test_youtube_caption_word_segs() {
    let cues = vec![YoutubeCaptionCue {
        start_ms: 12_000.0,
        duration_ms: 2_500.0,
        text: "Xin chào thế giới".to_string(),
        segs: vec![
            YoutubeCaptionSeg {
                text: "Xin".into(),
                offset_ms: 0.0,
            },
            YoutubeCaptionSeg {
                text: "chào".into(),
                offset_ms: 450.0,
            },
            YoutubeCaptionSeg {
                text: "thế giới".into(),
                offset_ms: 900.0,
            },
        ],
    }];
    let synced = parse_youtube_captions_full(&cues);
    assert_eq!(synced.bubbles.len(), 4);
    assert_eq!(synced.lines.len(), 1);
    assert!((synced.bubbles[1].start_time - 12.45).abs() < 0.01);
}

#[test]
fn test_yrc_word_level_and_tlyric_merge() {
    let yrc = r#"{"t":0,"c":[{"tx":"作词: Test"}]}
[10000,3200](10000,600,0)Hel(10600,600,0)lo (11200,900,0)world
[14000,2500](14000,500,0)夜(14500,500,0)に(15000,800,0)駆ける"#;
    let tlyric = "[00:10.05] Xin chào thế giới\n[00:14.00] Chạy vào màn đêm";
    assert_eq!(detect_lyric_format(yrc), LyricFormat::Yrc);
    let synced = parse_yrc_full(yrc, Some(tlyric));
    assert_eq!(synced.lines.len(), 2);
    assert_eq!(synced.lines[0].text, "Hello world");
    assert_eq!(
        synced.lines[0].secondary.as_deref(),
        Some("Xin chào thế giới")
    );
    assert_eq!(synced.lines[1].secondary.as_deref(), Some("Chạy vào màn đêm"));
    assert_eq!(synced.bubbles[0].text, "Hello");
    assert!((synced.bubbles[0].start_time - 10.0).abs() < 0.01);
    assert!((synced.bubbles[0].end_time - 11.2).abs() < 0.01);
    assert_eq!(synced.bubbles[1].text, "world");
}

#[test]
fn test_krc_word_level_and_language_block() {
    let lang_json =
        r#"{"version":1,"content":[{"language":0,"type":1,"lyricContent":[["Xin ","chào"]]}]}"#;
    let b64 = base64::engine::general_purpose::STANDARD.encode(lang_json);
    let krc = format!(
        "[offset:0]\n[language:{b64}]\n[5000,2000]<0,500,0>Hel<500,500,0>lo <1000,800,0>there"
    );
    assert_eq!(detect_lyric_format(&krc), LyricFormat::Krc);
    let synced = parse_krc_full(&krc);
    assert_eq!(synced.lines.len(), 1);
    assert_eq!(synced.lines[0].text, "Hello there");
    assert_eq!(synced.lines[0].secondary.as_deref(), Some("Xin chào"));
    assert_eq!(synced.bubbles.len(), 2);
    assert!((synced.bubbles[0].start_time - 5.0).abs() < 0.01);
    assert!((synced.bubbles[1].start_time - 6.0).abs() < 0.01);
}

#[test]
fn test_ttml_amll_syllables_and_translation() {
    let ttml = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
  <body><div>
<p begin="00:12.000" end="00:15.500"><span begin="00:12.000" end="00:12.800">Shine</span> <span begin="00:12.900" end="00:14.100">bright &amp; clear</span><span ttm:role="x-bg"><span begin="00:13.200" end="00:14.000">(ooh yeah)</span></span><span ttm:role="x-translation">Tỏa sáng rực rỡ</span></p>
  </div></body>
</tt>"#;
    assert_eq!(detect_lyric_format(ttml), LyricFormat::Ttml);
    let synced = parse_ttml_full(ttml);
    assert_eq!(synced.lines.len(), 1);
    assert_eq!(synced.lines[0].text, "Shine bright & clear");
    assert_eq!(synced.lines[0].secondary.as_deref(), Some("Tỏa sáng rực rỡ"));
    assert!(synced.bubbles.iter().all(|b| !b.text.contains("ooh")));
    assert!(synced.bubbles.len() >= 2);
    assert_eq!(synced.bubbles[0].text, "Shine");
    assert!((synced.bubbles[0].start_time - 12.0).abs() < 0.01);
}

#[test]
fn test_dense_youtube_speech_captions_strictly_monotonic_and_staggered() {
    // Simulates fast spoken YouTube speech (like Jim Rohn ~6 words/sec) where cues
    // have overlapping durations and high word counts — must NEVER overflow or collide!
    let cues = vec![
        YoutubeCaptionCue {
            start_ms: 10_000.0,
            duration_ms: 5_000.0, // rolling ASR duration exceeds next cue start!
            text: "Indifference is one of the seven silent killers of personal success and happiness today"
                .to_string(),
            segs: vec![],
        },
        YoutubeCaptionCue {
            start_ms: 12_200.0,
            duration_ms: 4_800.0,
            text: "and you must guard your mind against doubt worry and indecision every day"
                .to_string(),
            segs: vec![
                YoutubeCaptionSeg { text: "and you must".into(), offset_ms: 0.0 },
                YoutubeCaptionSeg { text: "guard your mind".into(), offset_ms: 450.0 },
                YoutubeCaptionSeg { text: "against doubt worry".into(), offset_ms: 950.0 },
                YoutubeCaptionSeg { text: "and indecision every day".into(), offset_ms: 2800.0 },
            ],
        },
        YoutubeCaptionCue {
            start_ms: 14_300.0,
            duration_ms: 2_500.0,
            text: "because discipline shapes your destiny".to_string(),
            segs: vec![],
        },
    ];

    let synced = parse_youtube_captions_full(&cues);
    assert!(synced.bubbles.len() >= 28);

    for i in 1..synced.bubbles.len() {
        let prev = &synced.bubbles[i - 1];
        let curr = &synced.bubbles[i];
        assert!(
            curr.start_time >= prev.start_time + 0.04,
            "Bubble {} ({}) overlapped bubble {} ({}): {:.3} vs {:.3}",
            i,
            curr.text,
            i - 1,
            prev.text,
            curr.start_time,
            prev.start_time
        );
        assert!(
            (curr.flow_x - prev.flow_x).abs() >= 0.20,
            "Adjacent bubbles {} and {} should stagger horizontally: {:.2} vs {:.2}",
            prev.text,
            curr.text,
            prev.flow_x,
            curr.flow_x
        );
    }
}

#[test]
fn test_long_spoken_caption_sentence_preserves_full_duration() {
    let cues = vec![
        YoutubeCaptionCue {
            start_ms: 0.0,
            duration_ms: 11_500.0,
            text: "Một câu văn truyện dài nhiều vế có nhịp đọc kéo dài hơn mười giây liên tục không bị nén thời gian".to_string(),
            segs: vec![],
        },
        YoutubeCaptionCue {
            start_ms: 11_800.0,
            duration_ms: 4_000.0,
            text: "Câu tiếp theo bắt đầu sau đó".to_string(),
            segs: vec![],
        },
    ];
    let synced = parse_youtube_captions_full(&cues);
    assert_eq!(synced.lines.len(), 2);
    assert!(
        synced.lines[0].end_time >= 10.5,
        "Long spoken caption sentence should not be clamped to 6s, got {:.2}s",
        synced.lines[0].end_time
    );
}

#[test]
fn test_yrc_krc_ttml_monotonic_and_karaoke_slice_integrity() {
    // Out-of-order duet lines in TTML: line 2 starts earlier than line 1!
    let duet_ttml = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
  <body><div>
<p begin="00:20.000" end="00:23.000"><span begin="00:20.000" end="00:21.000">Second</span> <span begin="00:21.000" end="00:22.500">line</span></p>
<p begin="00:10.000" end="00:13.000"><span begin="00:10.000" end="00:11.000">First</span> <span begin="00:11.000" end="00:12.500">line</span></p>
  </div></body>
</tt>"#;
    let synced = parse_ttml_full(duet_ttml);
    assert_eq!(synced.lines.len(), 2);
    assert_eq!(synced.lines[0].text, "First line");
    assert_eq!(synced.lines[1].text, "Second line");

    // Verify strict monotonicity of bubbles AND exact contiguous line slices for KaraokeLine!
    for i in 1..synced.bubbles.len() {
        assert!(synced.bubbles[i].start_time > synced.bubbles[i - 1].start_time);
    }
    let l0_words: Vec<&str> = synced.bubbles[synced.lines[0].word_start_idx..synced.lines[0].word_end_idx]
        .iter()
        .map(|b| b.text.as_str())
        .collect();
    let l1_words: Vec<&str> = synced.bubbles[synced.lines[1].word_start_idx..synced.lines[1].word_end_idx]
        .iter()
        .map(|b| b.text.as_str())
        .collect();
    assert_eq!(l0_words, vec!["First", "line"]);
    assert_eq!(l1_words, vec!["Second", "line"]);
}

#[test]
fn test_ttml_and_krc_language_filtering() {
    // TTML with both Chinese (first!) and Vietnamese translation on English song -> MUST pick Vietnamese!
    let ttml_multi = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
  <body><div>
<p begin="00:05.000" end="00:08.000">
  <span begin="00:05.000" end="00:06.500">Hello</span> <span begin="00:06.500" end="00:08.000">world</span>
  <span ttm:role="x-translation" xml:lang="zh-Hans">你好世界</span>
  <span ttm:role="x-translation" xml:lang="vi">Xin chào thế giới</span>
</p>
  </div></body>
</tt>"#;
    let s_vi = parse_ttml_full(ttml_multi);
    assert_eq!(s_vi.lines[0].secondary.as_deref(), Some("Xin chào thế giới"));

    // TTML with ONLY unsolicited Chinese translation on Vietnamese song -> MUST drop it!
    let ttml_zh_only = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
  <body><div>
<p begin="00:05.000" end="00:08.000">
  <span begin="00:05.000" end="00:08.000">Nơi này có anh</span>
  <span ttm:role="x-translation" xml:lang="zh-Hans">这里有我</span>
</p>
  </div></body>
</tt>"#;
    let s_drop = parse_ttml_full(ttml_zh_only);
    assert_eq!(s_drop.lines[0].secondary, None);

    // KRC with Chinese `[language:]` on English track -> MUST drop it!
    let zh_lang_json =
        r#"{"version":1,"content":[{"language":0,"type":1,"lyricContent":[["你好","世界"]]}]}"#;
    let b64 = base64::engine::general_purpose::STANDARD.encode(zh_lang_json);
    let krc = format!("[language:{b64}]\n[5000,2000]<0,500,0>Hello <500,800,0>world");
    let s_krc = parse_krc_full(&krc);
    assert_eq!(s_krc.lines[0].secondary, None);
}

#[test]
fn test_export_warped_lrc_roundtrip() {
    let orig = "[00:10.00] <00:10.00> Đêm <00:11.00> buông\n[00:20.00] <00:20.00> Nhẹ <00:21.00> trôi";
    let synced = parse_lrc_full(orig, 30.0);
    let mut tm = crate::clock::LyricTimeMap::default();
    // Speed Up 1.25x + 12s DJ intro: lyric 10s -> media 20s, lyric 20s -> media 28s
    tm.add_or_update_anchor(20.0, 10.0);
    tm.add_or_update_anchor(28.0, 20.0);

    let exported = export_warped_lrc(&synced.lines, &synced.bubbles, &tm, None).unwrap();
    let reparsed = parse_lrc_full(&exported, 40.0);
    assert_eq!(reparsed.lines.len(), 2);
    assert!((reparsed.lines[0].start_time - 20.0).abs() < 0.05);
    assert!((reparsed.lines[1].start_time - 28.0).abs() < 0.05);
}

#[test]
fn test_short_line_before_long_instrumental_not_stretched_to_5_6s() {
    let lrc = "[00:10.00] Em ơi\n[00:35.00] Sau đoạn nhạc dạo dài hai mươi lăm giây";
    let synced = parse_lrc_full(lrc, 50.0);
    assert_eq!(synced.lines.len(), 2);
    let span = synced.lines[0].end_time - synced.lines[0].start_time;
    assert!(
        span <= 2.6,
        "2-word line before 25s break must stay snappy (<=2.6s), got {span:.2}s"
    );
}

#[test]
fn test_yrc_parens_krc_spacer_translation_and_clamped_export() {
    // 1. YRC parser MUST preserve parenthesized ad-libs like `(Yeah)` and `(Ooh)`!
    let yrc = "[1000,3000](1000,500,0)Hello (1500,700,0)(Yeah) (2200,800,0)world (Ooh)";
    let parsed_yrc = parse_yrc_full(yrc, None);
    assert_eq!(parsed_yrc.lines.len(), 1);
    assert!(
        parsed_yrc.lines[0].text.contains("(Yeah)")
            && parsed_yrc.lines[0].text.contains("(Ooh)"),
        "YRC lost parenthesized lyrics: {}",
        parsed_yrc.lines[0].text
    );

    // 2. KRC `[language:]` MUST stay aligned after an empty/spacer `[ms,dur]` line!
    let lang_json = r#"{"version":1,"content":[{"language":0,"type":1,"lyricContent":[["Line one"],["Spacer"],["Line two"]]}]}"#;
    let b64 = base64::engine::general_purpose::STANDARD.encode(lang_json);
    let krc = format!(
        "[language:{b64}]\n[1000,2000]<0,500,0>第一句\n[3500,1000]\n[5000,2000]<0,500,0>第二句"
    );
    let parsed_krc = parse_krc_full(&krc);
    assert_eq!(parsed_krc.lines.len(), 2);
    assert_eq!(parsed_krc.lines[0].secondary.as_deref(), Some("Line one"));
    assert_eq!(parsed_krc.lines[1].secondary.as_deref(), Some("Line two"));

    // 3. `detect_lyric_format` detects YRC even after 40 leading JSON credit lines
    let mut long_yrc = String::new();
    for i in 0..40 {
        long_yrc.push_str(&format!("{{\"t\":{i},\"c\":[{{\"tx\":\"credit\"}}]}}\n"));
    }
    long_yrc.push_str("[5000,2000](5000,500,0)Hello (5500,500,0)world\n");
    assert_eq!(detect_lyric_format(&long_yrc), LyricFormat::Yrc);

    // 4. Exporting multiple lines clamped to 00:00.00 keeps monotonic timestamps so none are dropped!
    let clamped_orig = "[00:02.00] Line A\n[00:05.00] Line B\n[00:08.00] Line C";
    let s_orig = parse_lrc_full(clamped_orig, 20.0);
    let mut tm = crate::clock::LyricTimeMap::default();
    tm.set_offset_ms(12_000); // Shifts all 3 lines <= 0.0s
    let exported = export_warped_lrc(&s_orig.lines, &s_orig.bubbles, &tm, None).unwrap();
    let reparsed = parse_lrc_full(&exported, 20.0);
    assert_eq!(reparsed.lines.len(), 3);
}

#[test]
fn test_krc_romanization_type0_fallback_and_elrc_special_chars() {
    // 1. KRC with only type=0 romanization block falls back cleanly to secondary subtitle
    let lang_json = r#"{"version":1,"content":[{"language":0,"type":0,"lyricContent":[["sa","ra","ng"],["ha","e"]]}]}"#;
    let b64 = base64::engine::general_purpose::STANDARD.encode(lang_json);
    let krc = format!(
        "[language:{b64}]\n[1000,2000]<0,600,0>사<600,700,0>랑<1300,700,0>해\n[4000,2000]<0,800,0>해"
    );
    let parsed_krc = parse_krc_full(&krc);
    assert_eq!(parsed_krc.lines.len(), 2);
    assert_eq!(parsed_krc.lines[0].secondary.as_deref(), Some("sa ra ng"));
    assert_eq!(parsed_krc.lines[1].secondary.as_deref(), Some("ha e"));

    // 2. Enhanced LRC preserves literal `<3` text and long slow lines (> 5.6s) without clipping
    let elrc = "[00:10.00] <00:10.00>Love <00:13.50><3 <00:17.50>forever\n[00:25.00] <00:25.00>Next";
    let parsed_elrc = parse_lrc_full(elrc, 40.0);
    assert_eq!(parsed_elrc.lines.len(), 2);
    assert!(
        parsed_elrc.lines[0].text.contains("<3"),
        "Enhanced LRC dropped '<3': {}",
        parsed_elrc.lines[0].text
    );
    let last_word_first_line = parsed_elrc
        .bubbles
        .iter()
        .filter(|b| b.line_index == 0)
        .max_by(|a, b| a.start_time.total_cmp(&b.start_time))
        .expect("words for line 0");
    assert!(
        last_word_first_line.start_time >= 17.4 && parsed_elrc.lines[0].end_time > 17.5,
        "Enhanced LRC truncated long line > 5.6s: end={:.2}",
        parsed_elrc.lines[0].end_time
    );
}

#[test]
fn test_parsers_reject_nan_inf_and_long_fraction() {
    // 1. Long fractional LRC timestamp (>= 310 digits) must NOT produce NaN
    let long_frac = format!("[00:01.{}] Hello world\n[00:05.00] Second line", "9".repeat(320));
    let lrc = parse_lrc_full(&long_frac, 30.0);
    assert!(lrc.lines.iter().all(|l| l.start_time.is_finite() && l.end_time.is_finite()));
    assert!(lrc.bubbles.iter().all(|b| b.start_time.is_finite() && b.end_time.is_finite()));

    // 2. [offset:NaN] / [offset:-inf] must NOT poison timestamps
    let bad_off = "[offset:-inf]\n[00:02.00] Hello\n[00:05.00] World";
    let lrc_off = parse_lrc_full(bad_off, 30.0);
    assert_eq!(lrc_off.lines.len(), 2);
    assert!(lrc_off.lines.iter().all(|l| l.start_time.is_finite() && l.end_time.is_finite()));

    // 3. YRC & KRC with NaN / inf must be rejected cleanly
    let bad_yrc = "[NaN,1000](NaN,500,0)Hi\n[inf,1000](inf,500,0)There\n[1000,2000](1000,500,0)Good";
    let yrc = parse_yrc_full(bad_yrc, None);
    assert_eq!(yrc.lines.len(), 1);
    assert!(yrc.lines.iter().all(|l| l.start_time.is_finite() && l.end_time.is_finite()));

    let bad_krc = "[inf,1000]<NaN,500,0>Hi\n[1000,2000]<0,500,0>Good";
    let krc = parse_krc_full(bad_krc);
    assert_eq!(krc.lines.len(), 1);
    assert!(krc.lines.iter().all(|l| l.start_time.is_finite() && l.end_time.is_finite()));

    // 4. TTML with NaN / inf must be rejected cleanly
    let bad_ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="NaN" end="inf">Bad</p><p begin="00:01.000" end="00:03.000">Good</p></div></body></tt>"#;
    let ttml = parse_ttml_full(bad_ttml);
    assert_eq!(ttml.lines.len(), 1);
    assert!(ttml.lines.iter().all(|l| l.start_time.is_finite() && l.end_time.is_finite()));

    // 5. YouTube CC with NaN / Infinity cues must be filtered out
    let bad_cc = vec![
        YoutubeCaptionCue {
            start_ms: f64::INFINITY,
            duration_ms: f64::NAN,
            text: "Bad cue".to_string(),
            segs: Vec::new(),
        },
        YoutubeCaptionCue {
            start_ms: 1000.0,
            duration_ms: f64::INFINITY,
            text: "Good cue".to_string(),
            segs: vec![YoutubeCaptionSeg {
                offset_ms: f64::NAN,
                text: "Good".to_string(),
            }],
        },
    ];
    let yt = parse_youtube_captions_full(&bad_cc);
    assert_eq!(yt.lines.len(), 1);
    assert!(yt.lines.iter().all(|l| l.start_time.is_finite() && l.end_time.is_finite()));
    assert!(yt.bubbles.iter().all(|b| b.start_time.is_finite() && b.end_time.is_finite()));

    // 6. Plain lyrics with NaN / Infinity duration must not produce NaN/Inf timestamps
    let plain = parse_plain_lyrics_full("Hello world\nSecond line", f64::INFINITY);
    assert!(plain.lines.iter().all(|l| l.start_time.is_finite() && l.end_time.is_finite()));
}

#[test]
fn test_hangul_space_words_not_split_and_krc_jkpop_prefers_romaji() {
    // Space-delimited Korean words must NOT be chopped into 2-char kinetic fragments!
    let ko_words = split_line_into_words("사랑해요 영원히 함께해요");
    assert_eq!(ko_words, vec!["사랑해요", "영원히", "함께해요"]);
    // Unspaced Chinese/Japanese still chunks cleanly into 2-char kinetic tokens
    let zh_words = split_line_into_words("夜空中最亮的星");
    assert!(zh_words.len() >= 3);

    // KRC with Japanese primary + Chinese translation (type=1) + Romaji (type=0)
    // must align with NetEase `choose_secondary_lrc` and prefer Romaji for J/K-Pop!
    let lang_json = r#"{"content":[{"type":1,"lyricContent":[["在星光下起舞"]]},{"type":0,"lyricContent":[["Hoshi","no","shita","de"]]}]}"#;
    let lang_b64 = base64::engine::general_purpose::STANDARD.encode(lang_json);
    let krc = format!(
        "[language:{lang_b64}]\n[1000,3000]<0,500,0>星<500,500,0>の<1000,500,0>下<1500,500,0>で"
    );
    let parsed = parse_krc_full(&krc);
    assert_eq!(parsed.lines.len(), 1);
    assert_eq!(
        parsed.lines[0].secondary.as_deref(),
        Some("Hoshi no shita de"),
        "KRC on J/K-Pop should prefer Romaji (type=0) over Chinese translation (type=1)"
    );
}

#[test]
fn test_lrc_has_enhanced_word_tags_distinguishes_elrc_from_plain_lrc_and_emoticons() {
    assert!(lrc_has_enhanced_word_tags(
        "[00:10.00] <00:10.00>Hello <00:10.50>world"
    ));
    assert!(lrc_has_enhanced_word_tags(
        "[offset:0]\n[00:10.00] I <00:10.50>love <00:11.00>you"
    ));
    assert!(!lrc_has_enhanced_word_tags(
        "[00:10.00] I <3 you forever"
    ));
    assert!(!lrc_has_enhanced_word_tags(
        "[00:10.00] <3 and <text> are not timestamps"
    ));
    assert!(!lrc_has_enhanced_word_tags(""));
}

#[test]
fn project3_writer_preserves_neighbors_and_rejects_out_of_line() {
    let mut synced = parse_lrc_full("[00:01.00] aa bb\n[00:04.00] cc dd\n[00:07.00] ee ff", 10.0);
    let timings = |b: &[LyricWordBubble]| b.iter().map(|w| (w.start_time, w.end_time, w.emphasis)).collect::<Vec<_>>();
    let before = timings(&synced.bubbles);
    assert!(!apply_line_relative_word_timings(&synced.lines, &mut synced.bubbles, 2, &[(0, 500), (500, 9000)]));
    assert_eq!(timings(&synced.bubbles), before);
    let prior = synced.lines[1].word_start_idx - 1;
    synced.bubbles[prior].end_time = 4.15;
    let before = timings(&synced.bubbles);
    assert!(!apply_line_relative_word_timings(&synced.lines, &mut synced.bubbles, 1, &[(0, 500), (500, 1000)]));
    assert_eq!(timings(&synced.bubbles), before);
    assert!(apply_line_relative_word_timings(&synced.lines, &mut synced.bubbles, 1, &[(200, 500), (500, 1000)]));
    let after = timings(&synced.bubbles);
    assert_eq!(&after[..2], &before[..2]);
    assert_eq!(&after[4..], &before[4..]);
}
#[test]
fn test_apply_line_relative_word_timings_updates_emphasis_and_rejects_invalid_without_mutation() {
    let lrc = "[00:10.00] Em đi qua phố cũ\n[00:15.00] Đêm nay trời mưa";
    let mut synced = parse_lrc_full(lrc, 25.0);
    // Shrink line 0 span to 4.0s and line 1 start to 15.0s for exact expectations
    synced.lines[0].end_time = 14.0;
    let orig_bubbles: Vec<(f64, f64, f32)> = synced
        .bubbles
        .iter()
        .map(|b| (b.start_time, b.end_time, b.emphasis))
        .collect();

    // 1. Rejection: inverted start/end pair -> false, ZERO mutation
    let inverted_end = [(60, 420), (800, 400), (1180, 2400), (2400, 3100), (3100, 4000)];
    assert!(!apply_line_relative_word_timings(&synced.lines, &mut synced.bubbles, 0, &inverted_end));
    assert_eq!(
        synced.bubbles.iter().map(|b| (b.start_time, b.end_time, b.emphasis)).collect::<Vec<_>>(),
        orig_bubbles
    );

    // 2. Rejection: inverted start ordering -> false, ZERO mutation
    let inverted_order = [(60, 420), (1200, 1500), (900, 1800), (2400, 3100), (3100, 4000)];
    assert!(!apply_line_relative_word_timings(&synced.lines, &mut synced.bubbles, 0, &inverted_order));
    assert_eq!(
        synced.bubbles.iter().map(|b| (b.start_time, b.end_time, b.emphasis)).collect::<Vec<_>>(),
        orig_bubbles
    );

    // 3. Rejection: collapsed spacing (< 45ms) -> false, ZERO mutation
    let collapsed = [(60, 200), (80, 400), (1180, 2400), (2400, 3100), (3100, 4000)];
    assert!(!apply_line_relative_word_timings(&synced.lines, &mut synced.bubbles, 0, &collapsed));
    assert_eq!(
        synced.bubbles.iter().map(|b| (b.start_time, b.end_time, b.emphasis)).collect::<Vec<_>>(),
        orig_bubbles
    );

    // 4. Rejection: last word violates next_neighbor - 0.045 -> false, ZERO mutation
    let overflow_next = [(60, 420), (420, 1180), (1180, 2400), (2400, 4980), (4980, 5200)];
    assert!(!apply_line_relative_word_timings(&synced.lines, &mut synced.bubbles, 0, &overflow_next));
    assert_eq!(
        synced.bubbles.iter().map(|b| (b.start_time, b.end_time, b.emphasis)).collect::<Vec<_>>(),
        orig_bubbles
    );

    // 5. Happy path: updates start_time, end_time, and recomputes emphasis in place
    let valid = [(60, 420), (420, 1180), (1180, 2400), (2400, 3100), (3100, 4000)];
    let prev_len = synced.bubbles.len();
    assert!(apply_line_relative_word_timings(&synced.lines, &mut synced.bubbles, 0, &valid));
    assert_eq!(synced.bubbles.len(), prev_len);
    assert!((synced.bubbles[0].start_time - 10.06).abs() < 1e-6);
    assert!((synced.bubbles[2].start_time - 11.18).abs() < 1e-6);
    assert!((synced.bubbles[2].end_time - 12.40).abs() < 1e-6);
    let expected_emp = compute_word_emphasis(&synced.bubbles[2].text, 1.22, 0.788, false);
    assert!((synced.bubbles[2].emphasis - expected_emp).abs() < 1e-4);
    assert_eq!(
        (synced.bubbles[5].start_time, synced.bubbles[5].end_time),
        (orig_bubbles[5].0, orig_bubbles[5].1)
    );
}
