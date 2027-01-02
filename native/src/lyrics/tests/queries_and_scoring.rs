use super::*;

#[test]
fn test_vietnamese_title_artist_reversed_order() {
    let hyps = generate_query_hypotheses(
        "Nơi Này Có Anh - Sơn Tùng M-TP (Official Music Video)",
        "Sơn Tùng M-TP Official",
    );
    assert_eq!(hyps[0].0, "Nơi Này Có Anh");
    assert_eq!(hyps[0].1, "Sơn Tùng M-TP");
}

#[test]
fn test_western_artist_title_order_and_pipe() {
    let hyps = generate_query_hypotheses(
        "Sơn Tùng M-TP - Lạc Trôi [Official MV] | 4K",
        "Sơn Tùng M-TP Official",
    );
    assert_eq!(hyps[0].0, "Lạc Trôi");
    assert_eq!(hyps[0].1, "Sơn Tùng M-TP");

    let pipe_hyps = generate_query_hypotheses("LẦN CUỐI (đi bên em xót xa) | Ngọt", "Ngọt");
    assert_eq!(pipe_hyps[0].0, "LẦN CUỐI");
    assert_eq!(pipe_hyps[0].1, "Ngọt");
}

#[test]
fn test_vpop_artist_pipe_song_official_mv_and_cjk_brackets_and_slash() {
    // V-Pop MV format `Artist | SONG TITLE (5+ words) | OFFICIAL MUSIC VIDEO`
    let vpop = generate_query_hypotheses(
        "Sơn Tùng M-TP | CHÚNG TA CỦA HIỆN TẠI | OFFICIAL MUSIC VIDEO",
        "Sơn Tùng M-TP Official",
    );
    assert_eq!(vpop[0].0, "CHÚNG TA CỦA HIỆN TẠI");
    assert_eq!(vpop[0].1, "Sơn Tùng M-TP");

    // Japanese book brackets `YOASOBI「アイドル」 Official Music Video` must NOT delete アイドル!
    let jpop = generate_query_hypotheses(
        "YOASOBI「アイドル」 Official Music Video",
        "Ayase / YOASOBI",
    );
    assert_eq!(jpop[0].0, "アイドル");
    assert_eq!(jpop[0].1, "YOASOBI");

    // Slash format `夜に駆ける / YOASOBI`
    let slash = generate_query_hypotheses("夜に駆ける / YOASOBI", "Ayase / YOASOBI");
    assert_eq!(slash[0].0, "夜に駆ける");
    assert_eq!(slash[0].1, "YOASOBI");

    // Leading browser notification badge `(3) ` and hashtags `#shorts`
    let notif = generate_query_hypotheses(
        "(3) Nơi Này Có Anh - Sơn Tùng M-TP [Official MV] #shorts",
        "Sơn Tùng M-TP Official",
    );
    assert_eq!(notif[0].0, "Nơi Này Có Anh");
    assert_eq!(notif[0].1, "Sơn Tùng M-TP");

    // Re-up channel `7clouds` must be filtered out and both orientations emitted
    assert!(is_likely_reup_channel("7clouds"));
    assert!(is_likely_reup_channel("Nhạc Chill Buồn"));
    let reup = generate_query_hypotheses(
        "Billie Eilish - Birds of a Feather (Lyrics)",
        "7clouds",
    );
    assert!(reup.iter().any(|(t, a)| t == "Birds of a Feather" && a == "Billie Eilish"));
    assert!(!reup.iter().any(|(_, a)| a.eq_ignore_ascii_case("7clouds")));
}

#[test]
fn test_description_credits_and_keywords_extract_native_cjk_on_vietsub() {
    let desc = "\
[Vietsub + Pinyin] Đáp Án Của Bạn - A Nhũng
Tên bài hát: 你的答案 (Đáp Án Của Bạn)
Nguyên xướng: 阿冗 (A Nhũng)
Cảm ơn mọi người đã xem!";
    let credits = extract_description_credits(desc);
    assert!(!credits.is_empty());
    assert_eq!(credits[0].0, "你的答案");
    assert_eq!(credits[0].1, "阿冗");

    // Topic auto-generated description
    let topic = "Provided to YouTube by DistroKid\n\nCắt Đôi Nỗi Sầu · Tăng Duy Tân · Drum7\n\nSingle";
    let topic_credits = extract_description_credits(topic);
    assert_eq!(topic_credits[0].0, "Cắt Đôi Nỗi Sầu");
    assert_eq!(topic_credits[0].1, "Tăng Duy Tân");

    // YouTube keywords with native tags hidden behind Vietnamese title
    let kws = vec![
        "nhạc trung buồn".into(),
        "vietsub".into(),
        "你的答案".into(),
        "阿冗".into(),
        "tiktok 2026".into(),
    ];
    let clues = extract_keyword_clues(&kws, "[Vietsub] Đáp Án Của Bạn");
    assert_eq!(clues[0], "你的答案");
    assert_eq!(clues[1], "阿冗");

    // Local resolver prioritizes Content ID & Description native script
    let ctx = TrackContext {
        title: "[Vietsub] Đáp Án Của Bạn - Nhạc Hoa Buồn".into(),
        artist: "Kênh Nhạc Chill".into(),
        description: Some(desc.into()),
        keywords: kws,
        duration: 219.0,
        ..Default::default()
    };
    let resolved = resolver::resolve_local(&ctx);
    assert_eq!(resolved.canonical_title, "你的答案");
    assert_eq!(resolved.canonical_artist, "阿冗");
    assert_eq!(resolved.expected_lang, ScriptLang::Chinese);
    assert_eq!(resolved.resolve_source, "Mô tả video");

    // Content ID beats raw clickbait title
    let ctx_cid = TrackContext {
        title: "Bài hát hot nhất TikTok nghe là khóc".into(),
        artist: "Nhạc Hay Mỗi Ngày".into(),
        music_attribution: Some(MusicAttribution {
            track: "Idol".into(),
            artist: "YOASOBI".into(),
            album: "THE BOOK 3".into(),
        }),
        ..Default::default()
    };
    let res_cid = resolver::resolve_local(&ctx_cid);
    assert_eq!(res_cid.canonical_title, "Idol");
    assert_eq!(res_cid.canonical_artist, "YOASOBI");
    assert_eq!(res_cid.resolve_source, "YouTube Music ID");
    assert!(res_cid.artist_trusted);
}

#[test]
fn test_script_detection_and_language_mismatch_guard() {
    assert_eq!(detect_script_lang("Nơi Này Có Anh"), ScriptLang::Vietnamese);
    assert_eq!(detect_script_lang("Birds of a Feather"), ScriptLang::EnglishLatin);
    assert_eq!(detect_script_lang("你的答案"), ScriptLang::Chinese);
    assert_eq!(detect_script_lang("夜に駆ける"), ScriptLang::Japanese);
    assert_eq!(detect_script_lang("눈, 코, 입"), ScriptLang::Korean);

    let empty_tags = std::collections::HashSet::new();
    // Chinese lyrics returned for a Vietnamese song MUST receive massive rejection penalty!
    let cn_body = "[00:05.00] 也许世界就这样\n[00:10.00] 我也还在路上";
    let pen_vn_vs_cn = lyric_language_penalty(
        cn_body,
        "Nơi Này Có Anh (中文版)",
        ScriptLang::Vietnamese,
        "vi",
        &empty_tags,
    );
    assert!(pen_vn_vs_cn >= 900.0);

    // Vietnamese lyrics on Vietnamese song -> 0 penalty
    let vn_body = "[00:05.00] Em là ai từ đâu bước đến nơi đây dịu dàng pha sắc nắng";
    assert_eq!(
        lyric_language_penalty(
            vn_body,
            "Nơi Này Có Anh",
            ScriptLang::Vietnamese,
            "vi",
            &empty_tags
        ),
        0.0
    );
}

#[test]
fn test_unified_score_prevents_weak_yrc_from_beating_exact_lrclib() {
    let weak_yrc = MatchedLyrics {
        raw_lrc: "[1000,2000](1000,500,0)Wrong".into(),
        duration: 210.0,
        provider: "netease_yrc".into(),
        format: LyricFormat::Yrc,
        matched_duration: Some(210.0),
        matched_title: "Wrong Song".into(),
        matched_artist: "Other".into(),
        match_score: 520.0,
        title_sim: 0.56,
        artist_sim: 0.10,
        ..Default::default()
    };
    let exact_lrclib = MatchedLyrics {
        raw_lrc: "[00:05.00] Exact right lyrics".into(),
        duration: 210.0,
        provider: "lrclib_exact".into(),
        format: LyricFormat::Lrc,
        matched_duration: Some(210.0),
        matched_title: "Birds of a Feather".into(),
        matched_artist: "Billie Eilish".into(),
        match_score: 1120.0,
        title_sim: 1.0,
        artist_sim: 1.0,
        ..Default::default()
    };

    let picked = pick_best_from_pool(ProviderPool {
        amll_res: None,
        ex_res: Some(exact_lrclib),
        all_lrclib_candidates: &[],
        ne_res: Some(weak_yrc),
        qq_res: None,
        kg_res: None,
        all_hyps: &[("Birds of a Feather".into(), "Billie Eilish".into())],
        query_tags: &std::collections::HashSet::new(),
        target_dur: Some(210.0),
        duration: 210.0,
        artist_trusted: true,
        expected_lang: ScriptLang::EnglishLatin,
        expected_iso_lang: "en",
        provider_priority: &[ProviderId::Lrclib, ProviderId::Amll],
        allow_reference_fallback: false,
    })
    .expect("should pick exact lrclib over weak yrc");

    assert_eq!(picked.provider, "lrclib_exact");
}

#[test]
fn test_provider_priority_tiebreaker_and_catalog_parsers() {
    let lrclib_hit = MatchedLyrics {
        raw_lrc: "[00:05.00] 也许世界就这样".into(),
        duration: 219.0,
        provider: "lrclib_cleaned".into(),
        format: LyricFormat::Lrc,
        matched_duration: Some(219.0),
        matched_title: "你的答案".into(),
        matched_artist: "阿冗".into(),
        match_score: 1080.0,
        title_sim: 1.0,
        artist_sim: 1.0,
        ..Default::default()
    };
    let qq_hit = MatchedLyrics {
        raw_lrc: "[00:05.00] 也许世界就这样".into(),
        duration: 219.0,
        provider: "qqmusic".into(),
        format: LyricFormat::Lrc,
        matched_duration: Some(219.0),
        matched_title: "你的答案".into(),
        matched_artist: "阿冗".into(),
        match_score: 1060.0,
        title_sim: 1.0,
        artist_sim: 1.0,
        ..Default::default()
    };

    let picked = pick_best_from_pool(ProviderPool {
        amll_res: None,
        ex_res: Some(lrclib_hit),
        all_lrclib_candidates: &[],
        ne_res: None,
        qq_res: Some(qq_hit),
        kg_res: None,
        all_hyps: &[("你的答案".into(), "阿冗".into())],
        query_tags: &std::collections::HashSet::new(),
        target_dur: Some(219.0),
        duration: 219.0,
        artist_trusted: true,
        expected_lang: ScriptLang::Chinese,
        expected_iso_lang: "zh",
        provider_priority: &[ProviderId::QqMusic, ProviderId::Netease],
        allow_reference_fallback: false,
    })
    .expect("provider priority should prefer QQ Music when scores are close");
    assert_eq!(picked.provider, "qqmusic");

    let itunes = r#"{"resultCount":1,"results":[{"trackName":"BIRDS OF A FEATHER","artistName":"Billie Eilish","collectionName":"HIT ME HARD AND SOFT","trackTimeMillis":210373}]}"#;
    let it_cands = resolver::parse_itunes_candidates(itunes).unwrap();
    assert_eq!(it_cands.len(), 1);
    assert_eq!(it_cands[0].0, "BIRDS OF A FEATHER");
    assert_eq!(it_cands[0].1, "Billie Eilish");

    let deezer = r#"{"data":[{"title":"Cắt Đôi Nỗi Sầu","duration":184,"artist":{"name":"Tăng Duy Tân"},"album":{"title":"Single"}}]}"#;
    let dz_cands = resolver::parse_deezer_candidates(deezer).unwrap();
    assert_eq!(dz_cands[0].0, "Cắt Đôi Nỗi Sầu");
    assert_eq!(dz_cands[0].1, "Tăng Duy Tân");
}

#[test]
fn test_clean_text_unicode_case_expansion_no_panic() {
    assert_eq!(clean_single_text("İSTANBUL Official MV"), "İSTANBUL");
    assert_eq!(
        clean_single_text("İSTANBUL feat. Kelvin & Straße Official Video"),
        "İSTANBUL"
    );
    assert_eq!(clean_artist_text("İbrahim feat. Guest"), "İbrahim");
    assert_eq!(clean_single_text("Test 4koma mvc"), "Test 4koma mvc");
}

#[test]
fn test_cjk_and_unicode_token_similarity() {
    assert!(token_similarity("晴天", "晴天 周杰伦") > 0.4);
    assert!(token_similarity("夜に駆ける", "夜に駆ける YOASOBI") > 0.5);
    assert!((token_similarity("ÜBER ALLES", "uber alles") - 1.0).abs() < 0.01);
    assert!((token_similarity("ПРИВЕТ МИР", "привет мир") - 1.0).abs() < 0.01);
}

#[test]
fn test_duration_and_provider_cache_key_separation() {
    let p_all = ProviderConfig::default();
    let mut p_no_qq = p_all;
    p_no_qq.enable_qqmusic = false;

    let k_spotify = track_cache_key("son tung|lac troi", 232.0, p_all);
    let k_mv = track_cache_key("son tung|lac troi", 295.0, p_all);
    let k_no_qq = track_cache_key("son tung|lac troi", 232.0, p_no_qq);

    assert!(k_spotify.starts_with("v4|"));
    assert_ne!(k_spotify, k_mv, "Different song lengths must separate cache keys");
    assert_ne!(k_spotify, k_no_qq, "Provider toggle must invalidate stale cache key");
}

#[test]
fn test_secondary_lrc_filters_unsolicited_chinese_on_latin_track() {
    let latin = "[00:01.00] Hello world tonight";
    let cn_trans = Some("[00:01.00] 今晚你好世界".to_string());
    assert_eq!(choose_secondary_lrc(latin, cn_trans, None), None);

    let jp = "[00:01.00] 夜に駆ける";
    let roma = Some("[00:01.00] yoru ni kakeru".to_string());
    let cn = Some("[00:01.00] 向夜晚奔去".to_string());
    assert_eq!(
        choose_secondary_lrc(jp, cn, roma.clone()),
        roma,
        "Should prefer romalrc over Chinese translation for CJK track"
    );
}

#[test]
fn test_cache_ttl_negative_and_plain_logic() {
    let now = 1_700_000_000i64;
    let neg_fresh = DiskCacheEntry {
        cached_at_unix: now - 600,
        not_found: true,
        matched: None,
        candidates: Vec::new(),
    };
    assert!(matches!(
        evaluate_cache_entry(neg_fresh, now),
        CacheLookup::NegativeHit
    ));

    let neg_old = DiskCacheEntry {
        cached_at_unix: now - NEGATIVE_CACHE_TTL_SECS - 10,
        not_found: true,
        matched: None,
        candidates: Vec::new(),
    };
    assert!(matches!(
        evaluate_cache_entry(neg_old, now),
        CacheLookup::Miss
    ));

    let plain_old = DiskCacheEntry {
        cached_at_unix: now - PLAIN_CACHE_TTL_SECS - 10,
        not_found: false,
        matched: Some(MatchedLyrics {
            raw_lrc: "hello".into(),
            duration: 180.0,
            provider: "lrclib_plain".into(),
            is_plain: true,
            format: LyricFormat::Plain,
            ..Default::default()
        }),
        candidates: Vec::new(),
    };
    assert!(matches!(
        evaluate_cache_entry(plain_old, now),
        CacheLookup::Miss
    ));

    let synced_fresh = DiskCacheEntry {
        cached_at_unix: now - 100,
        not_found: false,
        matched: Some(MatchedLyrics {
            raw_lrc: "[00:01.00] hi".into(),
            duration: 180.0,
            provider: "netease_yrc".into(),
            is_plain: false,
            format: LyricFormat::Yrc,
            secondary_lrc: Some("[00:01.00] xin chào".into()),
            matched_duration: Some(180.0),
            ..Default::default()
        }),
        candidates: Vec::new(),
    };
    match evaluate_cache_entry(synced_fresh, now) {
        CacheLookup::Hit(m, cands) => {
            assert_eq!(m.provider, "cache:netease_yrc");
            assert_eq!(m.format, LyricFormat::Yrc);
            assert_eq!(m.secondary_lrc.as_deref(), Some("[00:01.00] xin chào"));
            assert_eq!(cands.len(), 1);
        }
        _ => panic!("Expected cache hit"),
    }

    let ref_old = DiskCacheEntry {
        cached_at_unix: now - REFERENCE_FALLBACK_CACHE_TTL_SECS - 10,
        not_found: false,
        matched: Some(MatchedLyrics {
            raw_lrc: "[00:01.00] hi".into(),
            duration: 180.0,
            provider: "lrclib_exact".into(),
            is_plain: false,
            format: LyricFormat::Lrc,
            is_reference_fallback: true,
            matched_duration: Some(180.0),
            ..Default::default()
        }),
        candidates: Vec::new(),
    };
    assert!(matches!(
        evaluate_cache_entry(ref_old, now),
        CacheLookup::Miss
    ));
}
