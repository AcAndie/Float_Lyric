//! Deterministic bug-reproduction tests created during the v0.6.0 read-only audit.
//!
//! Each `repro_*` test asserts the CURRENT buggy behavior on commit `5b02a10` so that
//! `cargo test` and `cargo clippy --all-targets -- -D warnings` execute cleanly while
//! deterministically proving every finding without modifying runtime code.
//! When a bug is fixed, invert/replace the corresponding `repro_*` test into a regression test.

use crate::align::{align_synced_to_cc, align_tokens};
use crate::alignment_monitor::AlignmentMonitor;
use crate::bridge_http::{
    requires_extension_origin_for_control, ExtensionOriginPin, RemoteControlPatch,
};
use crate::clock::{AutoSyncSource, LyricTimeMap, MediaClock, TimeAnchor};
use crate::config::AppConfig;
use crate::dsp_sync::{LiveDspAligner, VocalFrame, VocalMaskTemplate};
use crate::logger::redact_sensitive;
use crate::lrc::{
    export_warped_lrc, parse_lrc_full, parse_lrc_lines, parse_plain_lyrics_full, parse_ttml_full,
    parse_yrc_full, SyncedLine, YoutubeCaptionCue,
};
use crate::menu::should_show_clear_anchors;
use crate::providers::amll::stream_find_best_amll_in_reader;
use crate::providers::metadata::{detect_script_lang, lyric_language_penalty, score_lyric_candidate, ScriptLang};
use crate::providers::{
    choose_secondary_lrc, conflicts_named_remix, detect_version_tags, generate_query_hypotheses,
    named_remix_descriptor,
};
use std::collections::HashSet;
use std::io::Cursor;

fn make_cue(start_sec: f64, dur_sec: f64, text: &str) -> YoutubeCaptionCue {
    YoutubeCaptionCue {
        start_ms: start_sec * 1000.0,
        duration_ms: dur_sec * 1000.0,
        text: text.to_string(),
        segs: Vec::new(),
    }
}

#[test]
fn test_c1_amll_ttml_monolingual_translation_roman_and_wrong_language_gate() {
    let mono = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body><div>
        <p begin="00:05.000" end="00:09.000"><span begin="00:05.000" end="00:07.000">Đêm nay</span> <span begin="00:07.000" end="00:09.000">trời xanh</span></p>
        <p begin="00:10.000" end="00:14.000"><span begin="00:10.000" end="00:12.000">Ánh sáng</span> <span begin="00:12.000" end="00:14.000">nhẹ trôi</span></p>
        <p begin="00:15.000" end="00:19.000"><span begin="00:15.000" end="00:17.000">Gió thổi</span> <span begin="00:17.000" end="00:19.000">qua sông</span></p>
        <p begin="00:20.000" end="00:24.000"><span begin="00:20.000" end="00:22.000">Mùa thu</span> <span begin="00:22.000" end="00:24.000">bình yên</span></p>
    </div></body></tt>"#;

    let with_zh_trans = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body><div>
        <p begin="00:05.000" end="00:09.000"><span begin="00:05.000" end="00:07.000">Đêm nay</span> <span begin="00:07.000" end="00:09.000">trời xanh</span><span ttm:role="x-translation" xml:lang="zh-Hans">今晚天空蔚蓝</span></p>
        <p begin="00:10.000" end="00:14.000"><span begin="00:10.000" end="00:12.000">Ánh sáng</span> <span begin="00:12.000" end="00:14.000">nhẹ trôi</span><span ttm:role="x-translation" xml:lang="zh-Hans">光芒轻轻飘过</span></p>
        <p begin="00:15.000" end="00:19.000"><span begin="00:15.000" end="00:17.000">Gió thổi</span> <span begin="00:17.000" end="00:19.000">qua sông</span><span ttm:role="x-translation" xml:lang="zh-Hans">微风吹过河面</span></p>
        <p begin="00:20.000" end="00:24.000"><span begin="00:20.000" end="00:22.000">Mùa thu</span> <span begin="00:22.000" end="00:24.000">bình yên</span><span ttm:role="x-translation" xml:lang="zh-Hans">宁静的秋天啊</span></p>
    </div></body></tt>"#;

    let with_roman_and_en = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body><div>
        <p begin="00:05.000" end="00:09.000"><span begin="00:05.000" end="00:07.000">Đêm nay</span> <span begin="00:07.000" end="00:09.000">trời xanh</span><span ttm:role="x-roman">dem nay troi xanh</span><span ttm:role="x-translation" xml:lang="en">Blue sky tonight</span></p>
        <p begin="00:10.000" end="00:14.000"><span begin="00:10.000" end="00:12.000">Ánh sáng</span> <span begin="00:12.000" end="00:14.000">nhẹ trôi</span><span ttm:role="x-roman">anh sang nhe troi</span><span ttm:role="x-translation" xml:lang="en">Light drifts softly</span></p>
        <p begin="00:15.000" end="00:19.000"><span begin="00:15.000" end="00:17.000">Gió thổi</span> <span begin="00:17.000" end="00:19.000">qua sông</span><span ttm:role="x-roman">gio thoi qua song</span><span ttm:role="x-translation" xml:lang="en">Wind across river</span></p>
        <p begin="00:20.000" end="00:24.000"><span begin="00:20.000" end="00:22.000">Mùa thu</span> <span begin="00:22.000" end="00:24.000">bình yên</span><span ttm:role="x-roman">mua thu binh yen</span><span ttm:role="x-translation" xml:lang="en">Peaceful autumn</span></p>
    </div></body></tt>"#;

    // Multi-line XML header on a Chinese-primary TTML must NOT leak Latin attrs to fool detector!
    let wrong_lang_primary = r#"<tt
        xmlns="http://www.w3.org/ns/ttml"
        xmlns:ttm="http://www.w3.org/ns/ttml#metadata"
        xmlns:itunes="http://music.apple.com/lyric_ttml_internal"><body><div>
        <p begin="00:05.000" end="00:09.000"><span begin="00:05.000" end="00:09.000">今晚天空蔚蓝</span></p>
        <p begin="00:10.000" end="00:14.000"><span begin="00:10.000" end="00:14.000">光芒轻轻飘过</span></p>
        <p begin="00:15.000" end="00:19.000"><span begin="00:15.000" end="00:19.000">微风吹过河面</span></p>
        <p begin="00:20.000" end="00:24.000"><span begin="00:20.000" end="00:24.000">宁静的秋天啊</span></p>
    </div></body></tt>"#;

    let empty = HashSet::new();
    let score_for = |body: &str| {
        score_lyric_candidate(
            1.0,
            Some(1.0),
            true,
            Some(180.0),
            Some(180.0),
            "Đêm Nay Trời Xanh",
            body,
            &empty,
            ScriptLang::Vietnamese,
            "vi",
        )
    };

    // 1..3: Monolingual, zh-Hans translation, and roman + en translation all score identically and preserve timings!
    let s_mono = score_for(mono).expect("monolingual Vietnamese TTML must be accepted");
    let s_zh = score_for(with_zh_trans).expect("Vietnamese TTML with zh-Hans x-translation must be accepted");
    let s_en = score_for(with_roman_and_en).expect("Vietnamese TTML with x-roman + en must be accepted");
    assert_eq!(detect_script_lang(mono), ScriptLang::Vietnamese);
    assert_eq!(detect_script_lang(with_zh_trans), ScriptLang::Vietnamese);
    assert_eq!(detect_script_lang(with_roman_and_en), ScriptLang::Vietnamese);
    assert!((s_mono - s_zh).abs() < 1e-6);
    assert!((s_mono - s_en).abs() < 1e-6);

    // End-to-end candidate -> parse preserves exact word timing and secondary selection
    let parsed_zh = crate::lrc::parse_any_lyrics(with_zh_trans, crate::lrc::LyricFormat::Ttml, None, 180.0);
    assert_eq!(parsed_zh.lines.len(), 4);
    assert_eq!(parsed_zh.lines[0].text, "Đêm nay trời xanh");
    assert_eq!(parsed_zh.lines[0].secondary, None, "Unsolicited zh-Hans dropped for Vietnamese track");
    assert!((parsed_zh.bubbles[parsed_zh.lines[0].word_start_idx].start_time - 5.0).abs() < 0.01);

    let parsed_en = crate::lrc::parse_any_lyrics(with_roman_and_en, crate::lrc::LyricFormat::Ttml, None, 180.0);
    assert_eq!(parsed_en.lines[0].secondary.as_deref(), Some("Blue sky tonight"));

    // 4: Truly wrong-language primary TTML must STILL be rejected!
    assert_eq!(detect_script_lang(wrong_lang_primary), ScriptLang::Chinese);
    assert!(lyric_language_penalty(wrong_lang_primary, "Đêm Nay Trời Xanh", ScriptLang::Vietnamese, "vi", &empty) >= 900.0);
    assert!(score_for(wrong_lang_primary).is_none());
}

#[test]
fn repro_b4_is_pure_noise_segment_drops_real_numeric_vn_and_single_letter_titles() {
    let h_2002 = generate_query_hypotheses("Anne-Marie - 2002 [Official Video]", "Anne-Marie");
    let h_22 = generate_query_hypotheses("Taylor Swift - 22", "Taylor Swift");
    let h_hot = generate_query_hypotheses("SEVENTEEN - HOT", "HYBE LABELS");
    let h_v = generate_query_hypotheses("V - Love Me Again", "HYBE LABELS");
    let h_vn = generate_query_hypotheses("Có Lỗi - Ca Sĩ Demo", "");

    println!(
        "[REPRO B4] 2002={h_2002:?} | 22={h_22:?} | HOT={h_hot:?} | V={h_v:?} | Có Lỗi={h_vn:?}"
    );
    // BUG: numeric / short / ordinary Vietnamese & English titles/artists are discarded as pure noise
    assert!(!h_2002.iter().any(|(t, _)| t == "2002"));
    assert!(!h_22.iter().any(|(t, _)| t == "22"));
    assert!(!h_hot.iter().any(|(t, _)| t.eq_ignore_ascii_case("hot")));
    assert!(!h_v.iter().any(|(_, a)| a.eq_ignore_ascii_case("v")));
    assert!(!h_vn.iter().any(|(t, _)| t == "Có Lỗi"));
}

#[test]
fn repro_b5_amll_prefilter_misses_unaccented_and_nfd_index_entries() {
    let empty = HashSet::new();

    // Case 5a: Accented query (all words accented) vs unaccented ASCII entry in amll_index.jsonl
    let ascii_jsonl =
        r#"{"rawLyricFile":"sample_ascii.ttml","metadata":[["musicName",["Mo Ho"]],["artists",["Ca Si A"]]]}"#;
    let hyps = vec![("Mơ Hồ".to_string(), "Ca Sĩ A".to_string())];
    let hit_ascii = stream_find_best_amll_in_reader(Cursor::new(ascii_jsonl), &hyps, &empty);

    // Case 5b: Accented query with 3+ char words vs unaccented ASCII entry
    let ascii_long_jsonl =
        r#"{"rawLyricFile":"sample_long.ttml","metadata":[["musicName",["Lac Troi"]],["artists",["Ca Si B"]]]}"#;
    let hyps_long = vec![("Lạc Trôi".to_string(), "Ca Sĩ B".to_string())];
    let hit_long = stream_find_best_amll_in_reader(Cursor::new(ascii_long_jsonl), &hyps_long, &empty);

    // Case 5c: Unaccented query vs NFD-decomposed entry in amll_index.jsonl (a+U+0323, o+U+0302)
    let nfd_jsonl = "{\"rawLyricFile\":\"sample_nfd.ttml\",\"metadata\":[[\"musicName\",[\"La\u{0323}c Tro\u{0302}i\"]],[\"artists\",[\"Ca Si B\"]]]}";
    let hyps_unaccented = vec![("Lac Troi".to_string(), "Ca Si B".to_string())];
    let hit_nfd = stream_find_best_amll_in_reader(Cursor::new(nfd_jsonl), &hyps_unaccented, &empty);

    println!("[REPRO B5] MoHo={hit_ascii:?} | LacTroi_ascii={hit_long:?} | LacTroi_nfd={hit_nfd:?}");
    // BUG: has_accented_latin returns false for pure ASCII and NFD combining marks, skipping folded_anchors
    assert!(hit_ascii.is_none());
    assert!(hit_long.is_none());
    assert!(hit_nfd.is_none());
}

#[test]
fn repro_b7_dj_artist_unicode_shift_and_named_remix_rejects_vinahouse() {
    // 7a: 'İ' U+0130 (2 bytes) -> "i\u{0307}" (3 bytes) shifts byte offset past end of string
    // causing strip_known_dj_artists to fail to strip "(DJ Snake)" -> false {"dj"} tag!
    let tags_dotted_i = detect_version_tags("İİ (DJ Snake)");
    // And duplicate non-boundary occurrence prevents stripping later valid "(DJ Snake)"
    let tags_repeat = detect_version_tags("xDJ Snake (DJ Snake)");

    // 7b: "Vinahouse" is misidentified as a specific named remixer
    let desc = named_remix_descriptor("Synthetic Track (Vinahouse Remix)");
    let conflict = conflicts_named_remix("Synthetic Track (Remix Vinahouse)", desc.as_deref());

    println!(
        "[REPRO B7] dotted_i_tags={tags_dotted_i:?} repeat_tags={tags_repeat:?} desc={desc:?} conflict={conflict}"
    );
    assert!(tags_dotted_i.contains("dj"));
    assert!(tags_repeat.contains("dj"));
    assert_eq!(desc.as_deref(), Some("vinahouse"));
    assert!(conflict);
}

#[test]
fn repro_b9_is_predominantly_cjk_fooled_by_ascii_lrc_headers() {
    let latin_main = "[00:05.00] Golden river flows quietly tonight";
    let cn_with_ascii_headers = "\
[ar:Synthetic Artist Name]
[ti:Golden River Flows Quietly Tonight]
[by:NetEaseTranslatorService]
[00:05.00] 金色河水静静流淌
[00:10.00] 今晚微风轻轻吹过";

    let picked = choose_secondary_lrc(latin_main, Some(cn_with_ascii_headers.to_string()), None);
    println!("[REPRO B9] secondary_picked_is_some={}", picked.is_some());
    // BUG: ASCII header metadata dilutes Hanzi ratio below 45%, letting unsolicited Chinese slip through
    assert!(picked.is_some());
}

#[test]
fn repro_align_piecewise_dialogue_break_breaks_under_100ms_jitter() {
    // 1.0x studio track with 42s MV dialogue break; adding realistic +0.10s jitter on post-break cue
    let lrc = "\
[00:10.00] Midnight streetlights flicker softly along the river walk
[00:18.00] Footsteps echo slowly under silver autumn rain tonight
[00:26.00] Holding onto memories before the northern winds arrive
[00:34.00] Distant sirens fading gently over quiet rooftops now
[00:46.00] Morning breaks with golden ribbons painting every cloud
[00:54.00] Voices rising together like a choir in the sunlit square
[01:02.00] Every shadow disappears beneath the warmth of spring
[01:10.00] Carrying this melody until the final curtain falls";
    let synced = parse_lrc_full(lrc, 90.0);

    let cc_with_jitter = vec![
        make_cue(15.0, 5.0, "Midnight streetlights flicker softly along the river walk"),
        make_cue(23.0, 5.0, "Footsteps echo slowly under silver autumn rain tonight"),
        make_cue(31.0, 5.0, "Holding onto memories before the northern winds arrive"),
        make_cue(39.0, 5.0, "Distant sirens fading gently over quiet rooftops now"),
        make_cue(58.0, 5.0, "Wait right here I need to tell you something important"),
        make_cue(72.0, 5.0, "Are you sure we should leave before sunrise tomorrow"),
        // Just +0.10s late (93.1 instead of 93.0) on first post-break cue
        make_cue(93.1, 5.0, "Morning breaks with golden ribbons painting every cloud"),
        make_cue(101.0, 5.0, "Voices rising together like a choir in the sunlit square"),
        make_cue(109.0, 5.0, "Every shadow disappears beneath the warmth of spring"),
        make_cue(117.0, 5.0, "Carrying this melody until the final curtain falls"),
    ];

    let res = align_synced_to_cc(&synced.lines, &cc_with_jitter, false);

    // Direct demonstration of the underlying LyricTimeMap::lyric_to_media 42s jump:
    let map = LyricTimeMap {
        lyric_rate: 1.0,
        anchors: vec![
            TimeAnchor { media_sec: 15.0, lyric_sec: 10.0 },
            TimeAnchor { media_sec: 39.0, lyric_sec: 34.0 },
            TimeAnchor { media_sec: 93.1, lyric_sec: 46.1 },
            TimeAnchor { media_sec: 117.0, lyric_sec: 70.0 },
        ],
        ..Default::default()
    };
    let mapped_media = map.lyric_to_media(46.0);
    println!(
        "[REPRO ALIGN-4] align_res_is_none={} | lyric_to_media(46.0)={mapped_media:.2}s (expected ~93.0s)",
        res.is_none()
    );
    // BUG: 46.0 < 46.1 enters preceding dialogue break segment and maps backward to 51.0s (42s error!)
    assert!((mapped_media - 51.0).abs() < 0.05);
    assert!(res.is_none());
}

#[test]
fn repro_align_validate_rejects_exact_track_with_filler_inside_20s_break() {
    let lrc = "\
[00:10.00] golden river flows quietly tonight
[00:16.00] silver lantern hanging above roof
[00:22.00] crystal raindrop falling over stone
[00:30.00] Oh
[00:48.00] autumn breeze carries distant voice
[00:54.00] morning sunlight wakes sleepy street
[01:00.00] velvet shadows walking beside bridge";
    let lines = parse_lrc_full(lrc, 70.0).lines;
    // Exact 0.00s-error studio CC for all 6 distinctive lines (skipping filler "Oh")
    let cc: Vec<_> = lines
        .iter()
        .filter(|l| l.text != "Oh")
        .map(|l| make_cue(l.start_time, 3.0, &l.text))
        .collect();

    let res = align_synced_to_cc(&lines, &cc, false);
    println!("[REPRO ALIGN-5] exact_0s_error_with_Oh_filler_res={res:?}");
    // BUG: span=26s > 20s and idx 4 > idx 2 + 1 sets hole=true and rejects exact 0.00s studio track!
    assert!(res.is_none());
}

#[test]
fn repro_align_exact_repeated_blocks_rejects_verified_chorus_with_adlib() {
    let lrc = "\
[00:05.00] unique opening verse river moonlight
[00:10.00] chorus alpha glowing bright tonight
[00:15.00] chorus bravo drifting through sky
[00:20.00] chorus charlie calling softly now
[00:25.00] unique middle bridge emerald valley
[00:30.00] chorus alpha glowing bright tonight
[00:35.00] chorus bravo drifting through sky
[00:40.00] chorus charlie calling softly now yeah
[00:45.00] unique closing verse lantern harbor";
    let lines = parse_lrc_full(lrc, 55.0).lines;
    // Exact 0.00s-error CC where second chorus omits the trailing "yeah" ad-lib
    let cc = vec![
        make_cue(5.0, 3.0, "unique opening verse river moonlight"),
        make_cue(10.0, 3.0, "chorus alpha glowing bright tonight"),
        make_cue(15.0, 3.0, "chorus bravo drifting through sky"),
        make_cue(20.0, 3.0, "chorus charlie calling softly now"),
        make_cue(25.0, 3.0, "unique middle bridge emerald valley"),
        make_cue(30.0, 3.0, "chorus alpha glowing bright tonight"),
        make_cue(35.0, 3.0, "chorus bravo drifting through sky"),
        make_cue(40.0, 3.0, "chorus charlie calling softly now"),
        make_cue(45.0, 3.0, "unique closing verse lantern harbor"),
    ];

    let res = align_synced_to_cc(&lines, &cc, false);
    println!("[REPRO ALIGN-6] exact_0s_error_chorus_adlib_res={res:?}");
    // BUG: exact_repeated_blocks matches only chorus #1 and discards 0.00s-error YtCcVerified!
    assert!(res.is_none());
}

#[test]
fn repro_clock_slope_range_mismatch_062_165_vs_055_185() {
    // 1.75x Nightcore with 3 anchors -> seg_slope 1.75 > 1.65 bypasses linear interpolation
    let tm_fast = LyricTimeMap {
        lyric_rate: 1.70,
        anchors: vec![
            TimeAnchor { media_sec: 10.0, lyric_sec: 10.0 },
            TimeAnchor { media_sec: 50.0, lyric_sec: 80.0 },
            TimeAnchor { media_sec: 90.0, lyric_sec: 148.0 },
        ],
        ..Default::default()
    };
    let before_a1 = tm_fast.media_to_lyric(49.9);
    let at_a1 = tm_fast.media_to_lyric(50.0);
    let jump_fast = at_a1 - before_a1;

    // 0.58x Slowed with 2 anchors -> seg_slope 0.58 < 0.62 enters DJ-drop hold branch
    let tm_slow = LyricTimeMap {
        lyric_rate: 0.58,
        anchors: vec![
            TimeAnchor { media_sec: 10.0, lyric_sec: 10.0 },
            TimeAnchor { media_sec: 50.0, lyric_sec: 33.2 },
        ],
        ..Default::default()
    };
    let slow_before = tm_slow.media_to_lyric(49.95);
    let slow_at = tm_slow.media_to_lyric(50.0);

    println!(
        "[REPRO CLOCK-8] 1.75x: before={before_a1:.2} at={at_a1:.2} jump={jump_fast:.2}s | 0.58x: before={slow_before:.2} at={slow_at:.2}"
    );
    assert!(jump_fast > 2.0);
    assert!((slow_at - slow_before) > 0.075);
}

#[test]
fn repro_clock_and_export_repeated_chorus_and_cut_verse_bugs() {
    // 9a: Repeated chorus anchor followed by outro anchor corrupts lyric_to_media by ~25s
    let mut tm = LyricTimeMap::default();
    tm.add_or_update_anchor(10.0, 10.0);
    tm.add_or_update_anchor(50.0, 50.0);
    tm.add_or_update_anchor(60.0, 20.0); // repeat chorus
    tm.add_or_update_anchor(80.0, 60.0); // outro
    let forward_55 = tm.media_to_lyric(55.0);
    let inverse_55 = tm.lyric_to_media(55.0);

    // 9b: export_warped_lrc drops repeated chorus occurrence at media=90s
    let tm_repeat = LyricTimeMap {
        lyric_rate: 1.0,
        anchors: vec![
            TimeAnchor { media_sec: 10.0, lyric_sec: 10.0 },
            TimeAnchor { media_sec: 50.0, lyric_sec: 50.0 },
            TimeAnchor { media_sec: 90.0, lyric_sec: 20.0 },
        ],
        ..Default::default()
    };
    let raw_repeat = "[00:10.00] verse one\n[00:20.00] chorus alpha\n[00:30.00] chorus bravo\n[00:50.00] verse two";
    let synced_repeat = parse_lrc_full(raw_repeat, 120.0);
    let exported_repeat = export_warped_lrc(&synced_repeat.lines, &synced_repeat.bubbles, &tm_repeat);
    let reparsed_repeat = parse_lrc_full(&exported_repeat, 120.0);
    let lines_near_90 = reparsed_repeat.lines.iter().filter(|l| l.start_time >= 80.0).count();

    // 10: Cut-verse export spills past post-cut anchor by >1.0s
    let raw_cut: String = (0..22)
        .map(|i| format!("[00:{:02}.00] cut line {i}", 40 + i * 2))
        .collect::<Vec<_>>()
        .join("\n");
    let synced_cut = parse_lrc_full(&raw_cut, 100.0);
    let tm_cut = LyricTimeMap {
        lyric_rate: 1.0,
        anchors: vec![
            TimeAnchor { media_sec: 40.0, lyric_sec: 40.0 },
            TimeAnchor { media_sec: 50.0, lyric_sec: 80.0 },
        ],
        ..Default::default()
    };
    let exported_cut = export_warped_lrc(&synced_cut.lines, &synced_cut.bubbles, &tm_cut);
    let reparsed_cut = parse_lrc_full(&exported_cut, 100.0);
    let post_cut_line = reparsed_cut
        .lines
        .iter()
        .find(|l| l.text.contains("cut line 20"))
        .expect("cut line 20 present");

    println!(
        "[REPRO CLOCK-9/10] media_to_lyric(55)={forward_55:.2} lyric_to_media(55)={inverse_55:.2} | repeat_near_90={lines_near_90} | post_cut_ts={:.2}s (expected 50.00s)",
        post_cut_line.start_time
    );
    assert!((forward_55 - 55.0).abs() < 0.01);
    assert!((inverse_55 - 79.94).abs() < 0.05);
    assert_eq!(lines_near_90, 0);
    assert!(post_cut_line.start_time > 50.8);
}

#[test]
fn repro_lrc_parser_and_export_bugs() {
    // 11: A2 Enhanced LRC drops leading word before first <mm:ss.xx>
    let a2 = parse_lrc_full("[00:10.00] Alpha <00:10.50>bravo <00:11.00>charlie", 30.0);
    let a2_words: Vec<&str> = a2.bubbles.iter().map(|b| b.text.as_str()).collect();

    // 12: YRC '♪' line leaves orphaned bubble merged into next line
    let yrc = "[10000,2000](10000,2000,0)♪\n[15000,2000](15000,500,0)Alpha (15500,500,0)bravo";
    let yrc_parsed = parse_yrc_full(yrc, None);
    let yrc_line0_words: Vec<&str> = yrc_parsed.bubbles
        [yrc_parsed.lines[0].word_start_idx..yrc_parsed.lines[0].word_end_idx]
        .iter()
        .map(|b| b.text.as_str())
        .collect();

    // 13: Dense plain lyrics collapse trailing bubbles onto identical start_time
    let dense = parse_plain_lyrics_full(&"word ".repeat(300), 20.0);
    let same_start_tail = dense
        .bubbles
        .windows(2)
        .filter(|w| (w[0].start_time - w[1].start_time).abs() < 1e-9)
        .count();

    // 16: export_warped_lrc injects spaces into unspaced CJK text
    let cjk = parse_lrc_full("[00:10.00] 夜空中最亮的星", 30.0);
    let cjk_exported = export_warped_lrc(&cjk.lines, &cjk.bubbles, &LyricTimeMap::default());
    let cjk_roundtrip = parse_lrc_full(&cjk_exported, 30.0);

    // 17: [offset:+6000] clamps early lines to 0.0 before bilingual merge, dropping line 3
    let off_lines =
        parse_lrc_lines("[offset:+6000]\n[00:01.00] Line One\n[00:03.00] Line Two\n[00:05.00] Line Three");

    // 19: Thai tone marks (Mai Ek U+0E48 / Mai Tho U+0E49) shatter words into space-separated fragments;
    // Hebrew Niqqud & Arabic Harakat are not stripped so vocalized vs unvocalized forms never match.
    let th_tone = align_tokens("ไม่ก้าว");
    let he_vocalized = align_tokens("שָׁלוֹם");
    let he_plain = align_tokens("שלום");
    let ar_vocalized = align_tokens("مُحَمَّدْ");
    let ar_plain = align_tokens("محمد");

    println!(
        "[REPRO PARSER] a2={a2_words:?} | yrc_l0={yrc_line0_words:?} | plain_dups={same_start_tail} | cjk_rt='{}' | offset_lines={} | th={th_tone:?} he_eq={} ar_eq={}",
        cjk_roundtrip.lines[0].text,
        off_lines.len(),
        he_vocalized == he_plain,
        ar_vocalized == ar_plain
    );

    assert_eq!(a2_words, vec!["bravo", "charlie"]);
    assert_eq!(yrc_line0_words, vec!["♪", "Alpha", "bravo"]);
    assert!(same_start_tail > 50);
    assert_eq!(cjk_roundtrip.lines[0].text, "夜空 中最 亮的星");
    assert_eq!(off_lines.len(), 1);
    assert_eq!(off_lines[0].secondary.as_deref(), Some("Line Two"));
    assert_eq!(th_tone, vec!["ไม", "ก", "าว"]);
    assert_ne!(he_vocalized, he_plain);
    assert_ne!(ar_vocalized, ar_plain);
}

#[test]
fn test_ttml_punctuation_br_nested_spans_and_instrumental_symbol() {
    let ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><head><metadata><param name="p1"/></metadata></head><body><div>
        <p begin="00:01.000" end="00:04.000"><span begin="00:01.000" end="00:02.000">Alpha</span>, <span begin="00:02.000" end="00:04.000">bravo</span>!</p>
        <p begin="00:05.000" end="00:08.000">Alpha<br/>bravo</p>
        <p begin="00:09.000" end="00:12.000"><span style="s1"><span begin="00:09.000" end="00:10.200">Gamma</span> <span begin="00:10.400" end="00:12.000">delta</span></span></p>
        <p begin="00:13.000" end="00:14.000"><span begin="00:13.000" end="00:14.000">♪</span></p>
        <p begin="00:15.000" end="00:18.000"><span begin="00:15.000" end="00:16.500">Epsilon</span> <span begin="00:16.500" end="00:18.000">zeta</span></p>
    </div></body></tt>"#;

    let parsed = parse_ttml_full(ttml);
    assert_eq!(parsed.lines.len(), 4, "♪ line must not create a line or orphan bubble");
    assert_eq!(parsed.lines[0].text, "Alpha, bravo!");
    assert_eq!(parsed.lines[1].text, "Alpha bravo");
    assert_eq!(parsed.lines[2].text, "Gamma delta");
    // Nested wrapper <span> must preserve word-level timestamps (10.4s for 'delta', NOT uniform 10.5s!)
    let delta_b = &parsed.bubbles[parsed.lines[2].word_start_idx + 1];
    assert_eq!(delta_b.text, "delta");
    assert!((delta_b.start_time - 10.4).abs() < 0.01, "nested span lost timing: {}", delta_b.start_time);
    // Line after ♪ must NOT contain an orphaned '♪' bubble
    let l3_words: Vec<&str> = parsed.bubbles
        [parsed.lines[3].word_start_idx..parsed.lines[3].word_end_idx]
        .iter()
        .map(|b| b.text.as_str())
        .collect();
    assert_eq!(l3_words, vec!["Epsilon", "zeta"]);
    // count_meaningful_lyric_lines must ignore <param> and count only the 4 real <p> lines
    assert_eq!(crate::providers::metadata::count_meaningful_lyric_lines(ttml), 4);
}

#[test]
fn test_h8_dsp_mid_refinement_locks_at_1x_17x_and_2x_playback_rates() {
    let lines: Vec<SyncedLine> = (0..24)
        .map(|i| SyncedLine {
            start_time: 10.0 + i as f64 * 4.0,
            end_time: 12.2 + i as f64 * 4.0,
            text: format!("line {i}"),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 0,
        })
        .collect();

    for playback_rate in [1.0f64, 1.7, 2.0] {
        let tpl = VocalMaskTemplate::from_lines(&lines, 140.0);
        let mut aligner = LiveDspAligner::new(tpl, 10.0, 0.0, true);
        let mut locked = None;
        for step in 0..2000 {
            let media_t = step as f64 * 0.02 * playback_rate;
            if media_t > 95.0 {
                break;
            }
            let on = lines
                .iter()
                .any(|l| media_t + 1.5 >= l.start_time && media_t + 1.5 <= l.end_time);
            let frame = VocalFrame {
                media_t,
                is_audible_audio: true,
                vocal_prob: if on { 0.92 } else { 0.05 },
                vocal_energy: if on { 0.8 } else { 0.1 },
                ..Default::default()
            };
            if let Some(u) = aligner.push_frame(frame) {
                locked = Some(u.offset_sec);
            }
        }
        let got = locked.unwrap_or_else(|| {
            panic!("mid refinement failed to fire at playback_rate={playback_rate}x")
        });
        assert!(
            (got - 1.5).abs() <= 0.25,
            "playback_rate={playback_rate}x: expected ~+1.5s, got {got:.2}s"
        );
    }
}

#[test]
fn test_alignment_monitor_mute_safe_and_handles_overlapping_duet_spans() {
    let spans = vec![
        (1.0, 2.2),
        (3.0, 4.7),
        (6.0, 7.3),
        (8.0, 9.6),
        (11.0, 12.1),
        (13.0, 15.1),
        (16.0, 16.8),
        (18.0, 20.0),
    ];
    let map = LyricTimeMap::default();
    let mut mon = AlignmentMonitor::default();
    let mut fired_during_mute = None;
    for i in 0..950 {
        let t = i as f64 * 0.02;
        let muted = t >= 11.0;
        let on = spans.iter().any(|(a, b)| *a <= t - 1.6 && t - 1.6 < *b);
        let frame = VocalFrame {
            media_t: t,
            is_audible_audio: !muted,
            vocal_prob: if on { 0.95 } else { 0.05 },
            ..Default::default()
        };
        if let Some(d) = mon.push(frame, &map, &spans) {
            if muted {
                fired_during_mute = Some((t, d));
                break;
            }
        }
    }
    assert!(
        fired_during_mute.is_none(),
        "AlignmentMonitor must ignore muted frames, got {fired_during_mute:?}"
    );
    assert!(!mon.blocked, "AlignmentMonitor must not block during mute");

    // Unmuting after a 2s mute gap on a properly synced song must NOT cause a false DriftWarning
    let mut mon_unmute = AlignmentMonitor::default();
    let long_spans: Vec<(f64, f64)> = vec![
        (1.0, 2.2),
        (3.0, 4.7),
        (6.0, 7.3),
        (8.0, 9.6),
        (11.0, 12.1),
        (14.0, 15.6),
        (17.0, 18.2),
        (19.5, 21.1),
        (22.0, 23.8),
        (25.0, 26.5),
        (28.0, 29.7),
    ];
    for i in 0..1500 {
        let t = i as f64 * 0.02;
        let muted = (10.0..12.5).contains(&t);
        let on = long_spans.iter().any(|(a, b)| *a <= t && t < *b);
        let frame = VocalFrame {
            media_t: t,
            is_audible_audio: !muted,
            vocal_prob: if on { 0.95 } else { 0.05 },
            ..Default::default()
        };
        assert!(
            mon_unmute.push(frame, &map, &long_spans).is_none(),
            "Unmuting on a synced track must not trigger a false DriftWarning at t={t:.2}"
        );
    }

    // Overlapping duet spans: long primary span (e.g. 1.0..4.5) overlapped by short bg span (1.5..2.1)
    // With genuine +1.6s drift, AlignmentMonitor must still recognize vocals inside the tail (2.1..4.5)!
    let duet_spans = vec![
        (1.0, 3.8),
        (1.4, 2.0),
        (5.5, 7.9),
        (6.0, 6.5),
        (9.5, 12.3),
        (10.0, 10.6),
        (14.0, 16.5),
        (14.5, 15.1),
        (18.0, 20.5),
        (18.4, 19.0),
        (22.0, 24.4),
        (22.5, 23.0),
    ];
    let mut mon_duet = AlignmentMonitor::default();
    let mut detected_duet_drift = None;
    for i in 0..1300 {
        let t = i as f64 * 0.02;
        let shifted = t - 1.6;
        let on = duet_spans.iter().any(|(a, b)| *a <= shifted && shifted < *b);
        let frame = VocalFrame {
            media_t: t,
            is_audible_audio: true,
            vocal_prob: if on { 0.95 } else { 0.05 },
            ..Default::default()
        };
        if let Some(d) = mon_duet.push(frame, &map, &duet_spans) {
            detected_duet_drift = Some(d);
            break;
        }
    }
    let got_drift = detected_duet_drift.expect("Overlapping duet spans must still detect +1.6s drift");
    assert!(
        (got_drift + 1.6).abs() <= 0.25,
        "Expected duet drift ~-1.6s, got {got_drift:.2}s"
    );
}

#[test]
fn test_bridge_origin_policy_guards_writes_and_ignores_reads() {
    // H9: Every file-mutating / config-writing / cache-deleting /control action requires extension Origin
    for patch in [
        RemoteControlPatch { action: Some("reset_time_map".to_string()), ..Default::default() },
        RemoteControlPatch { action: Some("tap_sync_first".to_string()), ..Default::default() },
        RemoteControlPatch { action: Some("open_release".to_string()), ..Default::default() },
        RemoteControlPatch { offset_ms: Some(500), ..Default::default() },
        RemoteControlPatch { adjust_offset_ms: Some(-100), ..Default::default() },
        RemoteControlPatch { lyric_rate: Some(1.15), ..Default::default() },
        RemoteControlPatch { low_ram_mode: Some(false), ..Default::default() },
        RemoteControlPatch { auto_sync_with_audio: Some(false), ..Default::default() },
    ] {
        assert!(
            requires_extension_origin_for_control(&patch),
            "Write/delete control patch must require extension Origin: {patch:?}"
        );
    }

    // Pure in-memory / ephemeral controls without file mutations do NOT require Origin pin
    for patch in [
        RemoteControlPatch { visible: Some(false), ..Default::default() },
        RemoteControlPatch { action: Some("toggle_play".to_string()), ..Default::default() },
        RemoteControlPatch { action: Some("toggle_showcase".to_string()), ..Default::default() },
        RemoteControlPatch { action: Some("resync_cc".to_string()), ..Default::default() },
        RemoteControlPatch { select_candidate_idx: Some(1), ..Default::default() },
    ] {
        assert!(
            !requires_extension_origin_for_control(&patch),
            "Ephemeral non-writing control patch should not require Origin: {patch:?}"
        );
    }

    // Read-only CORS check (`allows_cors`) must NOT mutate pin state; real extension can still pin first
    let pin = ExtensionOriginPin::default();
    let rival = "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let real_ext = "chrome-extension://bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    assert!(pin.allows_cors(rival), "Unpinned CORS read is allowed without pinning");
    assert!(
        pin.check_or_pin(real_ext),
        "Real extension must still be able to pin after a rival read-only request"
    );
    assert!(
        !pin.check_or_pin(rival),
        "Rival extension must be blocked after real extension pins"
    );
    assert!(
        !pin.allows_cors(rival),
        "Rival extension must NOT receive CORS echo once real extension is pinned"
    );
    assert!(pin.allows_cors(real_ext));
}

#[test]
fn repro_smtc_timelineless_pause_snaps_clock_to_zero() {
    let mut clock = MediaClock::new();
    clock.reset(90.0, true, 0.0, 1.0);
    // Simulate apply_smtc_snapshot pause branch (`state/mod.rs:797-800`):
    // `if snap.last_updated_unix_ms > 0 || !snap.is_playing` calls `sync_position(0.0, None, false)`
    clock.set_playing(false);
    clock.sync_position(0.0, None, false);
    let pos_after_pause = clock.current_time();

    println!("[REPRO SMTC-8] pos_after_timelineless_pause={pos_after_pause:.2}s (was 90.00s)");
    assert!((pos_after_pause - 0.0).abs() < 1e-6);
}

#[test]
fn test_hybrid_cc_escape_in_menu_and_config_ignores_audio_dsp_when_disabled() {
    // H6: Hybrid CC with 0 anchors & 1.0x rate MUST still surface Clear Anchors / Escape in Tray Menu
    assert!(should_show_clear_anchors(0, 1.0, true));
    assert!(!should_show_clear_anchors(0, 1.0, false));

    let mut cfg = AppConfig {
        auto_sync_with_audio: false,
        ..Default::default()
    };
    let mut dsp_map = LyricTimeMap {
        offset_ms: -4500,
        ..Default::default()
    };
    dsp_map.set_auto_synced(AutoSyncSource::AudioDsp);
    cfg.set_track_time_map("artist|song", 200.0, &dsp_map);
    cfg.set_track_time_map_for("vid_dsp_123", "artist|song", 200.0, &dsp_map);

    let mut manual_map = LyricTimeMap::default();
    manual_map.set_offset_ms(1200);
    cfg.set_track_time_map("artist|manual", 200.0, &manual_map);

    // When Audio DSP auto-sync is OFF, persisted AudioDsp maps must be ignored (identity),
    // while manual user-customized maps are still loaded.
    let loaded_sig = cfg.get_track_time_map("artist|song", 200.0);
    let loaded_vid = cfg.get_track_time_map_for("vid_dsp_123", "artist|song", 200.0);
    let loaded_manual = cfg.get_track_time_map("artist|manual", 200.0);
    assert!(loaded_sig.is_identity(), "AudioDsp map must be ignored when DSP is OFF");
    assert!(loaded_vid.is_identity(), "Video AudioDsp map must be ignored when DSP is OFF");
    assert_eq!(loaded_manual.offset_ms, 1200, "Manual map must still load when DSP is OFF");

    // Re-enabling Audio DSP allows persisted AudioDsp maps to load again
    cfg.auto_sync_with_audio = true;
    assert_eq!(cfg.get_track_time_map("artist|song", 200.0).offset_ms, -4500);
    assert_eq!(
        cfg.get_track_time_map_for("vid_dsp_123", "artist|song", 200.0).offset_ms,
        -4500
    );
}

#[test]
fn test_logger_redaction_preserves_dsp_key_and_redacts_secrets() {
    let dsp_log = "DSP word cache flushed: key=abc123def456 words=5";
    let kugou_url = "https://lyrics.kugou.com/download?id=1&accesskey=SUPERSECRET999&fmt=krc";
    let auth_hdr = "Authorization: Basic dXNlcjpwYXNz | Bearer  DOUBLE_SPACE_SECRET";
    let json_secret = r#"{"token": "tok_secret_123", "api_key": "key_secret_456", "ok": true}"#;
    let query_key = "https://api.example.com/v1?key=QUERYSECRET789&x=1";

    let r_dsp = redact_sensitive(dsp_log);
    let r_kugou = redact_sensitive(kugou_url);
    let r_auth = redact_sensitive(auth_hdr);
    let r_json = redact_sensitive(json_secret);
    let r_qkey = redact_sensitive(query_key);

    assert!(r_dsp.contains("key=abc123def456"), "Internal DSP cache key must not be redacted: {r_dsp}");
    assert!(!r_kugou.contains("SUPERSECRET999"), "accesskey= must be redacted: {r_kugou}");
    assert!(r_kugou.contains("accesskey=[REDACTED]"));
    assert!(!r_auth.contains("dXNlcjpwYXNz"), "Basic auth must be redacted: {r_auth}");
    assert!(!r_auth.contains("DOUBLE_SPACE_SECRET"), "Multi-space Bearer must be redacted: {r_auth}");
    assert!(!r_json.contains("tok_secret_123"), "JSON token must be redacted: {r_json}");
    assert!(!r_json.contains("key_secret_456"), "JSON api_key must be redacted: {r_json}");
    assert!(!r_qkey.contains("QUERYSECRET789"), "URL ?key= must still be redacted: {r_qkey}");
}
