use super::*;

#[test]
fn test_translated_cc_safely_skipped() {
    let french_lrc = "\
[00:10.00] Oh ma douce souffrance pourquoi s'acharner tu recommences
[00:16.00] Je ne suis qu'un être sans importance dans la nuit
[00:22.00] Sans lui je suis un peu paro je déambule seule dans le métro
[00:28.00] Une dernière danse pour oublier ma peine immense";
    let synced = parse_lrc_full(french_lrc, 60.0);

    let english_cc = vec![
        make_cue(15.0, 4.0, "Oh my sweet suffering why do you keep starting over again"),
        make_cue(21.0, 4.0, "I am only a being without any importance in the night"),
        make_cue(27.0, 4.0, "Without him I am lost wandering alone through the subway"),
        make_cue(33.0, 4.0, "One last dance to forget all my immense sorrow and pain"),
    ];

    assert!(
        align_synced_to_cc(&synced.lines, &english_cc, false).is_none(),
        "English translated CC must NOT attempt to align French lyrics"
    );
}

#[test]
fn test_cross_provider_consensus_rejects_wrong_outlier_and_calibrates_timing() {
    let good_lrc = "\
[00:10.00] Walking down the midnight avenue under neon skies
[00:16.00] Shadows dancing softly while the silver moonlight shines
[00:22.00] Every heartbeat echoes through the quiet autumn breeze
[00:28.00] Memories returning like the whisper in the trees
[00:34.00] Holding onto moments before morning comes around
[00:40.00] Lost inside the rhythm of this timeless glowing sound";
    let shifted_good_lrc = "\
[00:12.50] Walking down the midnight avenue under neon skies
[00:18.50] Shadows dancing softly while the silver moonlight shines
[00:24.50] Every heartbeat echoes through the quiet autumn breeze
[00:30.50] Memories returning like the whisper in the trees
[00:36.50] Holding onto moments before morning comes around
[00:42.50] Lost inside the rhythm of this timeless glowing sound";
    let wrong_song_lrc = "\
[00:10.00] Totally different unrelated lyrics about sunny beaches
[00:16.00] Palm trees swaying gently beside tropical blue waves
[00:22.00] Driving convertible cars along the California coast";

    let c_amll = MatchedLyrics {
        raw_lrc: shifted_good_lrc.into(),
        duration: 210.0,
        provider: "amll_ttml".into(),
        format: LyricFormat::Lrc,
        matched_duration: Some(210.0),
        ..Default::default()
    };
    let c_lrclib = MatchedLyrics {
        raw_lrc: good_lrc.into(),
        duration: 210.0,
        provider: "lrclib_exact".into(),
        format: LyricFormat::Lrc,
        matched_duration: Some(210.0),
        ..Default::default()
    };
    let c_qq = MatchedLyrics {
        raw_lrc: good_lrc.into(),
        duration: 210.0,
        provider: "qqmusic".into(),
        format: LyricFormat::Lrc,
        matched_duration: Some(210.0),
        ..Default::default()
    };
    let c_kugou_wrong = MatchedLyrics {
        raw_lrc: wrong_song_lrc.into(),
        duration: 210.0,
        provider: "kugou_krc".into(),
        format: LyricFormat::Lrc,
        matched_duration: Some(210.0),
        ..Default::default()
    };

    let pool = vec![c_amll.clone(), c_lrclib, c_qq, c_kugou_wrong];
    let cons = compute_cross_provider_consensus(&pool);
    assert!(cons[0].agreeing_providers >= 2 && cons[0].bonus_penalty >= 250.0);
    assert!(
        cons[3].bonus_penalty <= -350.0,
        "Wrong outlier must receive heavy penalty, got {}",
        cons[3].bonus_penalty
    );

    // Cross-provider timing calibration shifts +2.5s AMLL back into alignment with LRCLIB+QQ!
    let cal = calibrate_timing_across_providers(&c_amll, &pool, Some(210.0))
        .expect("should calibrate shifted AMLL against agreeing LRCLIB + QQ");
    assert_eq!(cal.mode, SyncMethod::CrossProviderMedian);
    assert!(
        (cal.time_map.offset_ms - 2500).abs() <= 80,
        "Expected ~+2500ms offset, got {}ms",
        cal.time_map.offset_ms
    );
}

#[test]
fn test_cjk_alignment_with_repeated_choruses_and_mv_intro() {
    // Japanese song with repeated chorus lines at 0:25 and 1:05, studio LRC vs MV (+12s intro)
    let lrc = "\
[00:10.00] 沈むように溶けてゆくように
[00:16.00] 二人だけの空が広がる夜に
[00:25.00] 騒がしい日々に笑えない君に
[00:32.00] 思い付く限り眩しい明日を
[00:48.00] 明けない夜に落ちてゆく前に
[01:05.00] 騒がしい日々に笑えない君に
[01:12.00] 思い付く限り眩しい明日を";
    let synced = parse_lrc_full(lrc, 90.0);

    let cc = vec![
        make_cue(22.0, 5.0, "沈むように溶けてゆくように"),
        make_cue(28.0, 5.0, "二人だけの空が広がる夜に"),
        make_cue(37.0, 5.0, "騒がしい日々に笑えない君に"),
        make_cue(44.0, 5.0, "思い付く限り眩しい明日を"),
        make_cue(60.0, 5.0, "明けない夜に落ちてゆく前に"),
        make_cue(77.0, 5.0, "騒がしい日々に笑えない君に"),
        make_cue(84.0, 5.0, "思い付く限り眩しい明日を"),
    ];

    let res = align_synced_to_cc(&synced.lines, &cc, false)
        .expect("should align Japanese lyrics with repeated choruses");
    assert_eq!(res.mode, SyncMethod::YtCcGlobalOffset);
    assert!(res.matched_lines >= 6);
    assert!((res.time_map.media_to_lyric(22.0) - 10.0).abs() < 0.25);
    assert!((res.time_map.media_to_lyric(77.0) - 65.0).abs() < 0.25);
}

#[test]
fn test_mv_long_dialogue_break_prefers_unit_rate_piecewise_over_tilted_ransac() {
    // 1.0x studio track with a 42-second acting/dialogue break inside the MV:
    // Part 1 at +5s offset, Part 2 at +47s offset. MUST resolve as rate ~1.0x piecewise,
    // never a distorted linear tempo warp!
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

    let cc = vec![
        make_cue(15.0, 5.0, "Midnight streetlights flicker softly along the river walk"),
        make_cue(23.0, 5.0, "Footsteps echo slowly under silver autumn rain tonight"),
        make_cue(31.0, 5.0, "Holding onto memories before the northern winds arrive"),
        make_cue(39.0, 5.0, "Distant sirens fading gently over quiet rooftops now"),
        make_cue(58.0, 5.0, "Wait right here I need to tell you something important"),
        make_cue(72.0, 5.0, "Are you sure we should leave before sunrise tomorrow"),
        make_cue(93.0, 5.0, "Morning breaks with golden ribbons painting every cloud"),
        make_cue(101.0, 5.0, "Voices rising together like a choir in the sunlit square"),
        make_cue(109.0, 5.0, "Every shadow disappears beneath the warmth of spring"),
        make_cue(117.0, 5.0, "Carrying this melody until the final curtain falls"),
    ];

    let res = align_synced_to_cc(&synced.lines, &cc, false)
        .expect("should align MV with 42s mid-song dialogue break");
    assert_eq!(
        res.mode,
        SyncMethod::YtCcPiecewise,
        "Expected YtCcPiecewise (not tilted tempo warp), got {:?} (rate={:.3})",
        res.mode,
        res.time_map.lyric_rate
    );
    assert!(
        (res.time_map.lyric_rate - 1.0).abs() < 0.03,
        "Unit-rate piecewise must preserve ~1.0x rate, got {:.3}",
        res.time_map.lyric_rate
    );
    assert!((res.time_map.media_to_lyric(15.0) - 10.0).abs() < 0.35);
    assert!((res.time_map.media_to_lyric(93.0) - 46.0).abs() < 0.35);
}

#[test]
fn test_tempo_warp_summary_label_handles_long_intro_over_59s() {
    // 1.25x Speed Up track AFTER a 70-second MV/DJ intro (> 59s -> uses anchor instead of offset_ms)
    let lrc = "\
[00:10.00] First shimmering chorus line racing through the neon sky
[00:20.00] Second heartbeat pulsing faster with electric summer bass
[00:30.00] Third bright wave crashing over crowded midnight streets
[00:40.00] Fourth soaring hook lifting everyone above the floor
[00:50.00] Fifth sparkling drop echoing across the horizon now
[01:00.00] Sixth final line glowing softly as the rhythm fades";
    let synced = parse_lrc_full(lrc, 75.0);

    // lyric = 1.25 * (media - 70) + 10 => media = 70 + (lyric - 10) / 1.25
    let cc = vec![
        make_cue(70.0, 4.0, "First shimmering chorus line racing through the neon sky"),
        make_cue(78.0, 4.0, "Second heartbeat pulsing faster with electric summer bass"),
        make_cue(86.0, 4.0, "Third bright wave crashing over crowded midnight streets"),
        make_cue(94.0, 4.0, "Fourth soaring hook lifting everyone above the floor"),
        make_cue(102.0, 4.0, "Fifth sparkling drop echoing across the horizon now"),
        make_cue(110.0, 4.0, "Sixth final line glowing softly as the rhythm fades"),
    ];

    let res = align_synced_to_cc(&synced.lines, &cc, false)
        .expect("should recover 1.25x speed up after 70s intro");
    assert_eq!(res.mode, SyncMethod::YtCcTempoWarp);
    assert!(!res.time_map.anchors.is_empty());
    // Summary label must reflect the real negative offset (~-77.5s), NOT `+0.0s`!
    assert!(
        !res.summary_label.contains("+0.0s"),
        "Summary label lost >59s intro offset: {}",
        res.summary_label
    );
    assert!((res.time_map.media_to_lyric(70.0) - 10.0).abs() < 0.4);
    assert!((res.time_map.media_to_lyric(110.0) - 60.0).abs() < 0.4);
}

#[test]
fn test_align_extreme_offset_no_i32_min_overflow() {
    // 1. Out-of-range timestamps (> 24h = 86_400_000 ms) are filtered by `build_cc_token_stream`
    //    and must cleanly return `None` without panicking on integer conversions.
    let lrc = "\
[00:10.00] First shimmering chorus line racing through the neon sky
[00:20.00] Second heartbeat pulsing faster with electric summer bass
[00:30.00] Third bright wave crashing over crowded midnight streets
[00:40.00] Fourth soaring hook lifting everyone above the floor
[00:50.00] Fifth sparkling drop echoing across the horizon now
[01:00.00] Sixth final line glowing softly as the rhythm fades";
    let synced = parse_lrc_full(lrc, 75.0);

    let make_shifted_cc = |base: f64| {
        vec![
            make_cue(base + 10.0, 4.0, "First shimmering chorus line racing through the neon sky"),
            make_cue(base + 20.0, 4.0, "Second heartbeat pulsing faster with electric summer bass"),
            make_cue(base + 30.0, 4.0, "Third bright wave crashing over crowded midnight streets"),
            make_cue(base + 40.0, 4.0, "Fourth soaring hook lifting everyone above the floor"),
            make_cue(base + 50.0, 4.0, "Fifth sparkling drop echoing across the horizon now"),
            make_cue(base + 60.0, 4.0, "Sixth final line glowing softly as the rhythm fades"),
        ]
    };

    let cc_over_24h = make_shifted_cc(2_500_000.0);
    assert!(
        align_synced_to_cc(&synced.lines, &cc_over_24h, false).is_none(),
        "Cues above 86_400s must be filtered cleanly without panicking"
    );

    // 2. Valid large offset inside 24h (> 59s MAX_OFFSET_MS) MUST verify via TimeAnchor
    //    with offset_ms == 0 and accurate media_to_lyric mapping (no i32 overflow or false Verified!).
    let base_in_range = 50_000.0;
    let cc_large = make_shifted_cc(base_in_range);
    let res = align_synced_to_cc(&synced.lines, &cc_large, false)
        .expect("In-range 50_000s offset must align cleanly via TimeAnchor");
    assert_eq!(res.mode, SyncMethod::YtCcGlobalOffset);
    assert_eq!(res.time_map.offset_ms, 0);
    assert!(
        !res.time_map.anchors.is_empty(),
        "Large offset > 59s must be represented as a TimeAnchor"
    );
    assert!(
        (res.time_map.media_to_lyric(base_in_range + 10.0) - 10.0).abs() < 0.35,
        "Expected media 50010s -> lyric ~10s, got {}",
        res.time_map.media_to_lyric(base_in_range + 10.0)
    );

    // 3. Direct integer boundary guard on LyricTimeMap::set_offset_ms (i32::MIN / i32::MAX)
    let mut tm = LyricTimeMap::default();
    tm.set_offset_ms(i32::MIN);
    assert_eq!(tm.offset_ms, crate::clock::MIN_OFFSET_MS);
    tm.set_offset_ms(i32::MAX);
    assert_eq!(tm.offset_ms, crate::clock::MAX_OFFSET_MS);
}

#[test]
fn test_speedup_tempo_warp_160x_nightcore() {
    let lrc = "\
[00:10.00] First shimmering chorus line racing through the neon sky
[00:26.00] Second heartbeat pulsing faster with electric summer bass
[00:42.00] Third bright wave crashing over crowded midnight streets
[00:58.00] Fourth soaring hook lifting everyone above the floor
[01:14.00] Fifth sparkling drop echoing across the horizon now
[01:30.00] Sixth final line glowing softly as the rhythm fades";
    let synced = parse_lrc_full(lrc, 110.0);

    // 1.60x Nightcore: lyric = 1.60 * media + 2.0 => media = (lyric - 2.0) / 1.60
    let cc = vec![
        make_cue(5.0, 4.0, "First shimmering chorus line racing through the neon sky"),
        make_cue(15.0, 4.0, "Second heartbeat pulsing faster with electric summer bass"),
        make_cue(25.0, 4.0, "Third bright wave crashing over crowded midnight streets"),
        make_cue(35.0, 4.0, "Fourth soaring hook lifting everyone above the floor"),
        make_cue(45.0, 4.0, "Fifth sparkling drop echoing across the horizon now"),
        make_cue(55.0, 4.0, "Sixth final line glowing softly as the rhythm fades"),
    ];

    let res = align_synced_to_cc(&synced.lines, &cc, false)
        .expect("should recover 1.60x Nightcore tempo warp");
    assert_eq!(res.mode, SyncMethod::YtCcTempoWarp);
    assert!(
        (res.time_map.lyric_rate - 1.60).abs() < 0.06,
        "Expected ~1.60x rate, got {:.3}",
        res.time_map.lyric_rate
    );
}

#[test]
fn test_phonetic_folding_not_applied_to_english_lyrics() {
    // English lyrics must NOT trigger Vietnamese phonetic folding (d/r->z, tr->ch, s/x->s)
    assert_eq!(token_match_sim_with_lang("day", "ray", false), 0.0);
    assert_eq!(token_match_sim_with_lang("train", "chain", false), 0.0);
    assert_eq!(token_match_sim_with_lang("say", "xay", false), 0.0);
    // Vietnamese lyrics MUST preserve Vietnamese ASR phonetic confusion matching!
    assert!(token_match_sim_with_lang("troi", "choi", true) >= 0.80);
    assert!(token_match_sim_with_lang("sau", "xau", true) >= 0.80);
    assert!(text_looks_vietnamese("Đêm nay trời mưa nhẹ rơi bên hiên"));
    assert!(!text_looks_vietnamese("Tonight the rain falls softly outside"));
}
