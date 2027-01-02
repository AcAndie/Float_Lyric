use super::*;

#[test]
fn prefer_simplest_verified_clock_and_reject_local_drift() {
    let words=["amber paper garden","bright copper raven","coral wind ocean","distant sky maple","evening candle yellow","forest mist valley"];
    let raw=words.iter().enumerate().map(|(i,w)|format!("[00:{:02}.00] {w}",5+9*i)).collect::<Vec<_>>().join("\n");
    let lines=parse_lrc_full(&raw,60.).lines;
    for (r,b,expected) in [(1.,0.,SyncMethod::YtCcVerified),(1.,3.,SyncMethod::YtCcGlobalOffset),(1.15,40.,SyncMethod::YtCcTempoWarp),(0.8,0.,SyncMethod::YtCcTempoWarp)] {
        let mut cc:Vec<_>=lines.iter().map(|l|make_cue(l.start_time/r+b,2.,&l.text)).collect();
        assert_eq!(align_synced_to_cc(&lines,&cc,false).unwrap().mode,expected);
        cc[2].start_ms+=5000.;
        assert!(align_synced_to_cc(&lines,&cc,false).is_none());
    }
}

#[test]
fn verified_model_tolerates_asr_dropped_first_word_and_missed_chorus_repeat() {
    let raw = "\
[00:05.00] golden river flows quietly tonight
[00:11.00] neon harbor chorus shining bright
[00:17.00] silver lantern hanging above roof
[00:23.00] velvet shadows walking beside bridge
[00:29.00] crystal raindrop falling over stone
[00:35.00] neon harbor chorus shining bright
[00:41.00] autumn breeze carries distant voice
[00:47.00] morning sunlight wakes sleepy street";
    let lines = parse_lrc_full(raw, 60.0).lines;
    // Simulate real YouTube Auto-ASR:
    // - line 3 drops word 0 ("velvet") so back-projection overlaps line 2's last token
    // - line 5 (2nd chorus repeat) is completely missed by ASR (only line 1's occurrence exists)
    let cc = vec![
        make_cue(5.0, 4.0, "golden river flows quietly tonight"),
        make_cue(11.0, 4.0, "neon harbor chorus shining bright"),
        make_cue(17.0, 4.0, "silver lantern hanging above roof"),
        make_cue(23.6, 3.5, "shadows walking beside bridge"),
        make_cue(29.0, 4.0, "crystal raindrop falling over stone"),
        make_cue(41.0, 4.0, "autumn breeze carries distant voice"),
        make_cue(47.0, 4.0, "morning sunlight wakes sleepy street"),
    ];
    let res = align_synced_to_cc(&lines, &cc, true)
        .expect("normal ASR with dropped leading word and missed chorus repeat must stay Verified");
    assert!(matches!(
        res.mode,
        SyncMethod::YtCcVerified | SyncMethod::YtCcGlobalOffset
    ));

    // Genuine structural swap (lines 2 and 4 swapped in video) must STILL be rejected!
    let mut swapped = cc.clone();
    swapped[2].text = "crystal raindrop falling over stone".into();
    swapped[4].text = "silver lantern hanging above roof".into();
    assert!(
        align_synced_to_cc(&lines, &swapped, true).is_none(),
        "swapped verse order must NOT pass verified clock alignment"
    );
}

#[test]
fn lrc_credit_headers_and_intro_fillers_do_not_disqualify_verified_alignment() {
    let raw = "\
[00:00.00] 作词 : Test Lyricist
[00:01.00] 作曲 : Test Composer
[00:03.00] Oh
[00:15.00] amber paper garden glowing softly
[00:21.00] bright copper raven crossing valley
[00:27.00] coral wind ocean calling loudly
[00:33.00] distant sky maple turning crimson
[00:39.00] evening candle yellow burning steady
[00:45.00] forest mist valley sleeping gently";
    let lines = parse_lrc_full(raw, 60.0).lines;
    let cc: Vec<_> = lines[3..]
        .iter()
        .map(|l| make_cue(l.start_time, 3.5, &l.text))
        .collect();
    let res = align_synced_to_cc(&lines, &cc, false)
        .expect("LRC credit headers 15s before first sung line must not disqualify Verified");
    assert_eq!(res.mode, SyncMethod::YtCcVerified);
}

#[test]
fn hybrid_recovers_extra_exact_repeated_block_with_online_text() {
    let mut lines = parse_lrc_full("[00:00]Unique opening amber pattern\n[00:04]Copper river sample alpha\n[00:08]Indigo garden sample bravo\n[00:12]Silver mountain sample charlie\n[00:16]Unique closing violet signal", 20.).lines;
    lines[1].secondary = Some("synthetic translation".into());
    let cues = [0, 1, 2, 3, 1, 2, 3, 4].iter().enumerate()
        .map(|(i, &j)| make_cue(i as f64 * 4., 3., &lines[j].text))
        .collect::<Vec<_>>();
    let h = hybrid_cc(&lines, &cues, &PreparedCcIndex::build(&cues).unwrap(), false).unwrap();
    assert_eq!(h.synced.lines.len(), cues.len());
    for idx in [1, 4] {
        assert_eq!(h.sources[idx], LineTimingSource::Cue);
        assert_eq!(h.synced.lines[idx].secondary.as_deref(), Some("synthetic translation"));
    }
    assert_eq!(h.synced.lines[4].start_time, 16.);
    assert!(h.info.time_map.is_identity());
}
#[test]
fn hybrid_cc_keeps_confirmed_lines_across_cues_within_segmented_cues_and_repeated_chorus() {
    let raw = "\
[00:05.00] unique opening verse river moonlight
[00:10.00] chorus first line glowing midnight
[00:15.00] chorus second line drifting slowly
[00:20.00] chorus third line calling softly
[00:25.00] chorus fourth line fading gently
[00:30.00] unique bridge verse emerald mountain
[00:35.00] chorus first line glowing midnight
[00:40.00] chorus second line drifting slowly
[00:45.00] chorus third line calling softly
[00:50.00] chorus fourth line fading gently
[00:55.00] unique closing verse lantern harbor
[01:05.00] missed neighbor one silver cloud
[01:10.00] missed neighbor two velvet ocean
[01:15.00] isolated unique final line beacon";
    let mut lines = parse_lrc_full(raw, 90.0).lines;
    lines[0].secondary = Some("dịch mở đầu".into());
    lines[5].secondary = Some("dịch đoạn nối".into());

    // Cues combine:
    // - line 0 split across TWO consecutive cues (cross-cue confirmed line!)
    // - 4-line repeated chorus (both occurrences bracketed by unique verses)
    // - line 5 inside a segmented ASR cue that ALSO has 1 extra leading ASR word
    // - line 13 isolated after 2 missed lines + 20s gap
    let cues = vec![
        make_cue(10.0, 2.0, "unique opening verse"),
        make_cue(12.2, 2.0, "river moonlight"),
        make_cue(15.0, 3.0, "chorus first line glowing midnight"),
        make_cue(20.0, 3.0, "chorus second line drifting slowly"),
        make_cue(25.0, 3.0, "chorus third line calling softly"),
        make_cue(30.0, 3.0, "chorus fourth line fading gently"),
        YoutubeCaptionCue {
            start_ms: 34_000.0,
            duration_ms: 4_500.0,
            text: "yeah unique bridge verse emerald mountain".into(),
            segs: vec![
                YoutubeCaptionSeg { text: "yeah".into(), offset_ms: 0.0 },
                YoutubeCaptionSeg { text: "unique".into(), offset_ms: 800.0 },
                YoutubeCaptionSeg { text: "bridge".into(), offset_ms: 1500.0 },
                YoutubeCaptionSeg { text: "verse".into(), offset_ms: 2200.0 },
                YoutubeCaptionSeg { text: "emerald".into(), offset_ms: 2900.0 },
                YoutubeCaptionSeg { text: "mountain".into(), offset_ms: 3600.0 },
            ],
        },
        make_cue(40.0, 3.0, "chorus first line glowing midnight"),
        make_cue(45.0, 3.0, "chorus second line drifting slowly"),
        make_cue(50.0, 3.0, "chorus third line calling softly"),
        make_cue(55.0, 3.0, "chorus fourth line fading gently"),
        make_cue(60.0, 3.0, "unique closing verse lantern harbor"),
        make_cue(85.0, 3.0, "isolated unique final line beacon"),
    ];
    let prep = PreparedCcIndex::build(&cues).unwrap();
    let h = hybrid_cc(&lines, &cues, &prep, true).unwrap();
    assert_eq!(h.info.mode, SyncMethod::HybridCc);
    // 1. Cross-cue line 0 preserved with its translation
    let l0 = h.synced.lines.iter().find(|l| l.text == lines[0].text);
    assert!(l0.is_some(), "cross-cue confirmed line 0 must be kept");
    assert_eq!(l0.unwrap().secondary.as_deref(), Some("dịch mở đầu"));
    // 2. Segmented cue with 1 stray leading word keeps line 5 + translation + WordOffsets
    let l5_idx = h.synced.lines.iter().position(|l| l.text == lines[5].text);
    assert!(l5_idx.is_some(), "line 5 inside segmented ASR cue must be kept");
    assert_eq!(h.synced.lines[l5_idx.unwrap()].secondary.as_deref(), Some("dịch đoạn nối"));
    assert_eq!(h.sources[l5_idx.unwrap()], LineTimingSource::WordOffsets);
    // 3. Repeated 4-line chorus (lines 2 & 3 in middle of chorus) kept via contextual margin
    let chorus_mid = h.synced.lines.iter().filter(|l| l.text == lines[2].text || l.text == lines[3].text).count();
    assert!(chorus_mid >= 4, "all 4 middle chorus occurrences should be confirmed, got {chorus_mid}");
    // 4. Isolated unique final line kept even when both prior lines were dropped
    assert!(
        h.synced.lines.iter().any(|l| l.text == lines[13].text),
        "isolated exact unique line must not be dropped when adjacent lines are missing"
    );
}

#[test]
fn ordered_score_never_reuses_chorus_tokens() {
    let hit = |line_idx, tok_start| LineCcCandidate {
        line_idx,
        tok_start,
        tok_end: tok_start + 3,
        score: 1.,
        t_media: tok_start as f64,
        t_lyric: line_idx as f64,
        cc_end_sec: 0.,
    };
    let path = run_piecewise_monotonic_dp(
        &[vec![hit(0, 0)], vec![hit(1, 1), hit(1, 4)], vec![hit(2, 0)]],
        None,
    );
    assert_eq!(path.len(), 2);
    assert_eq!(path[1].tok_start, 4);
}

#[test]
fn test_vietnamese_asr_mv_intro_offset_recovery() {
    // Studio LRC starts singing at 10s..46s
    let studio_lrc = "\
[00:10.00] Em là ai từ đâu bước đến nơi đây dịu dàng pha sắc nắng
[00:16.00] Vì câu ca em hát trong chiều mưa bay nhẹ nhàng
[00:22.00] Mùa xuân đến bên hiên nhà rộn ràng tiếng cười vang
[00:28.00] Cầm tay nhau đi qua bao con phố quen thuộc này
[00:34.00] Ngàn vì sao lung linh tỏa sáng trên bầu trời đêm
[00:40.00] Nơi này có anh luôn chờ đợi bước chân người về";
    let synced = parse_lrc_full(studio_lrc, 60.0);

    // Official MV has an 18.5s cinematic intro, PLUS YouTube ASR typos (missing diacritics, phonetic swaps!)
    let asr_cues = vec![
        make_cue(2.0, 4.0, "[Âm nhạc]"),
        make_cue(28.65, 5.2, "em la ai tu dau buoc den noi day ziu zang pha xac nang"),
        make_cue(34.60, 5.0, "vi cau ca em hat chong chieu mua bay nhe nhang"),
        make_cue(40.70, 5.0, "mua xuan den ben hien nha ron rang tieng cuoi vang"),
        make_cue(46.65, 5.0, "cam tai nhau di qua bao con pho quen thuoc nai"),
        make_cue(52.60, 5.0, "ngan vi xao lung linh toa sang chen bau choi dem"),
        make_cue(58.65, 5.0, "noi nai co anh luon cho doi buoc chan nguoi ve"),
    ];

    let res = align_synced_to_cc(&synced.lines, &asr_cues, true)
        .expect("should align Vietnamese studio LRC to noisy MV ASR");
    assert_eq!(res.mode, SyncMethod::YtCcGlobalOffset);
    assert!(res.matched_lines >= 5);
    // At MV media=28.5s -> should map to studio lyric ~10.0s (offset ≈ -18500ms)
    let mapped = res.time_map.media_to_lyric(28.5);
    assert!(
        (mapped - 10.0).abs() < 0.35,
        "Expected media 28.5s -> lyric ~10.0s, got {mapped:.2}s (offset_ms={})",
        res.time_map.offset_ms
    );
}

#[test]
fn test_speedup_tempo_warp_alignment() {
    // Original studio lyrics at 1.0x (10s, 20s, 30s, 40s, 50s, 60s)
    let lrc = "\
[00:10.00] Walking down the midnight avenue under neon skies
[00:20.00] Shadows dancing softly while the silver moonlight shines
[00:30.00] Every heartbeat echoes through the quiet autumn breeze
[00:40.00] Memories returning like the whisper in the trees
[00:50.00] Holding onto moments before morning comes around
[01:00.00] Lost inside the rhythm of this timeless glowing sound";
    let synced = parse_lrc_full(lrc, 80.0);

    // YouTube Speed Up 1.25x + 8s intro: t_media = 8.0 + (t_lyric - 10.0) / 1.25
    let cc = vec![
        make_cue(8.0, 5.0, "Walking down the midnight avenue under neon skies"),
        make_cue(16.0, 5.0, "Shadows dancing softly while the silver moonlight shines"),
        make_cue(24.0, 5.0, "Every heartbeat echoes through the quiet autumn breeze"),
        make_cue(32.0, 5.0, "Memories returning like the whisper in the trees"),
        make_cue(40.0, 5.0, "Holding onto moments before morning comes around"),
        make_cue(48.0, 5.0, "Lost inside the rhythm of this timeless glowing sound"),
    ];

    let res = align_synced_to_cc(&synced.lines, &cc, false)
        .expect("should recover 1.25x speed up + 8s intro");
    assert_eq!(res.mode, SyncMethod::YtCcTempoWarp);
    assert!(
        (res.time_map.lyric_rate - 1.25).abs() < 0.03,
        "Expected rate ~1.25x, got {:.3}x",
        res.time_map.lyric_rate
    );
    assert!((res.time_map.media_to_lyric(8.0) - 10.0).abs() < 0.35);
    assert!((res.time_map.media_to_lyric(48.0) - 60.0).abs() < 0.35);
}

#[test]
fn test_piecewise_mv_mid_song_dialogue_break() {
    let lrc = "\
[00:10.00] First verse opening line with clear distinctive words
[00:16.00] Second line continues telling our bright story tonight
[00:22.00] Third line builds momentum before the dramatic pause
[00:30.00] Chorus explodes back in after the cinematic skit
[00:36.00] Melody keeps soaring high across the golden horizon
[00:42.00] Final refrain resolves gently into peaceful silence";
    let synced = parse_lrc_full(lrc, 60.0);

    // Part 1 shifted by +10s (media 20, 26, 32), then 25s MV acting scene, Part 2 shifted by +35s (media 65, 71, 77)
    let cc = vec![
        make_cue(20.0, 4.0, "First verse opening line with clear distinctive words"),
        make_cue(26.0, 4.0, "Second line continues telling our bright story tonight"),
        make_cue(32.0, 4.0, "Third line builds momentum before the dramatic pause"),
        make_cue(44.0, 4.0, "Hey wait a minute did you hear that sound outside"),
        make_cue(65.0, 4.0, "Chorus explodes back in after the cinematic skit"),
        make_cue(71.0, 4.0, "Melody keeps soaring high across the golden horizon"),
        make_cue(77.0, 4.0, "Final refrain resolves gently into peaceful silence"),
    ];

    let res = align_synced_to_cc(&synced.lines, &cc, false)
        .expect("should detect piecewise MV dialogue break");
    assert_eq!(res.mode, SyncMethod::YtCcPiecewise);
    assert!(res.time_map.anchors.len() >= 2);
    assert!((res.time_map.media_to_lyric(20.0) - 10.0).abs() < 0.4);
    assert!((res.time_map.media_to_lyric(32.0) - 22.0).abs() < 0.4);
    assert!((res.time_map.media_to_lyric(65.0) - 30.0).abs() < 0.4);
    assert!((res.time_map.media_to_lyric(77.0) - 42.0).abs() < 0.4);
}

#[test]
fn test_plain_lyrics_forced_alignment_with_word_offsets() {
    let plain = "\
Đêm buông nhẹ trên miền cực quang xanh
Từng giọt sáng lơ lửng giữa bầu trời
Nhịp tim khẽ trôi theo làn mây trắng
Nghe thanh âm ngân vang trong im lặng
Dải ánh sáng trượt nhẹ qua từng chữ";

    let cc = vec![
        YoutubeCaptionCue {
            start_ms: 12_000.0,
            duration_ms: 4_000.0,
            text: "Đêm buông nhẹ trên miền cực quang xanh".into(),
            segs: vec![
                YoutubeCaptionSeg { text: "Đêm buông".into(), offset_ms: 0.0 },
                YoutubeCaptionSeg { text: "nhẹ trên".into(), offset_ms: 1000.0 },
                YoutubeCaptionSeg { text: "miền cực quang xanh".into(), offset_ms: 2100.0 },
            ],
        },
        make_cue(18.0, 4.0, "Từng giọt sáng lơ lửng giữa bầu trời"),
        // Missing line spans an 8s gap. Never invent its timing.
        make_cue(30.0, 4.0, "Nghe thanh âm ngân vang trong im lặng"),
        make_cue(36.0, 4.0, "Dải ánh sáng trượt nhẹ qua từng chữ"),
    ];

    let (synced, info) = align_plain_to_cc(plain, &cc, false, 45.0)
        .expect("should force-align plain lyrics onto YT CC");
    assert_eq!(info.mode, SyncMethod::HybridCc);
    assert_eq!(synced.lines.len(), 4);
    assert!((synced.lines[0].start_time - 12.0).abs() < 0.2);
    assert!((synced.lines[1].start_time - 18.0).abs() < 0.2);
    assert!((synced.lines[2].start_time-30.).abs()<0.2);
    assert!((synced.lines[3].start_time-36.).abs()<0.2);
    assert!(synced.bubbles.iter().all(|b|b.end_time<=22. || b.start_time>=30.));
}

#[test]
fn hybrid_keeps_translation_only_on_confirmed_lines_and_ignores_intro() {
    let mut lines=parse_lrc_full("[00:01]Alpha violet garden\n[00:05]Copper river bank\n[00:12]Amber orchid cloud\n[00:14]Deep winter storm",20.).lines;
    lines[0].secondary=Some("translation".into());
    let mut cues=vec![make_cue(20.,3.,"alpha violet garden"),make_cue(24.,3.,"some unrelated subtitle"),make_cue(105.,2.,"amber orchid cloud"),make_cue(109.,2.,"deep winter storm")];
    cues.push(make_cue(120.,2.,"[Music]"));
    let h=hybrid_cc(&lines,&cues,&PreparedCcIndex::build(&cues).unwrap(),true).unwrap();
    assert_eq!(h.sources.len(),4);
    assert_eq!(h.sources[1],LineTimingSource::Fallback);
    assert_eq!(h.synced.lines[0].secondary.as_deref(),Some("translation"));
    assert_eq!(h.synced.lines[0].start_time,20.);
    assert!(h.info.time_map.is_identity());
    assert!(h.synced.bubbles.iter().all(|b|b.end_time<=27. || b.start_time>=105.));
}
