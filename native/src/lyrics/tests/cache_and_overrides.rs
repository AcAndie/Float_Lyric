use super::*;

#[test]
fn test_remix_signature_separation_and_two_way_penalty() {
    let sig_orig = track_signature("Nơi Này Có Anh", "Sơn Tùng M-TP");
    let sig_remix = track_signature("Nơi Này Có Anh (Vinahouse Remix)", "Sơn Tùng M-TP");
    let sig_speed = track_signature("Nơi Này Có Anh (Speed Up)", "Sơn Tùng M-TP");
    assert_ne!(sig_orig, sig_remix);
    assert_ne!(sig_orig, sig_speed);
    assert_ne!(sig_remix, sig_speed);

    assert!(detect_version_tags("Live Forever - Oasis").is_empty());
    assert!(detect_version_tags("Discover Me").is_empty());
    assert!(detect_version_tags("Our House").is_empty());

    let plan_vh = generate_search_plan("Cắt Đôi Nỗi Sầu (Vinahouse Remix)", "Tăng Duy Tân");
    assert_eq!(plan_vh.version_kind, VersionKind::StructuralRemix);
    assert!(!plan_vh.remix_hyps.is_empty());
    assert!(plan_vh.remix_hyps[0].0.to_lowercase().contains("vinahouse"));

    let plan_su = generate_search_plan("Em Của Ngày Hôm Qua (Speed Up)", "Sơn Tùng M-TP");
    assert_eq!(plan_su.version_kind, VersionKind::LinearTempoShift);

    let pen_remix_cand =
        version_tag_penalty("Cắt Đôi Nỗi Sầu (Vinahouse Remix)", &plan_vh.query_tags);
    let pen_orig_cand = version_tag_penalty("Cắt Đôi Nỗi Sầu", &plan_vh.query_tags);
    assert!(pen_remix_cand < pen_orig_cand);

    // Real DJ artists MUST NOT be falsely penalized as StructuralRemix
    assert!(detect_version_tags("Lean On DJ Snake").is_empty());
    assert!(detect_version_tags("Wild Thoughts DJ Khaled").is_empty());
    assert_eq!(
        crate::providers::classify_version_kind(&detect_version_tags("Song (DJ Remix)")),
        VersionKind::StructuralRemix
    );

    // "Speed Up Ver", "Sped Up Version", "Slowed + Reverb Edit" -> LinearTempoShift (auto rate!)
    for title in [
        "Cupid (Sped Up Version)",
        "Nơi Này Có Anh (Speed Up Ver)",
        "After Dark (Slowed + Reverb Edit)",
    ] {
        let tags = detect_version_tags(title);
        assert_eq!(
            crate::providers::classify_version_kind(&tags),
            VersionKind::LinearTempoShift,
            "Expected LinearTempoShift for '{title}', got tags={tags:?}"
        );
    }

    // "Speed Up" and "Sped Up" unify to the same canonical tag (zero mismatch penalty!)
    let su_tags = detect_version_tags("Cupid (Speed Up)");
    assert_eq!(version_tag_penalty("Cupid (Sped Up)", &su_tags), 0.0);
}

#[test]
fn test_amll_duration_mismatch_yields_to_exact_lrclib_and_secondary_check() {
    let amll_short = MatchedLyrics {
        raw_lrc: "<tt></tt>".into(),
        duration: 200.0,
        provider: "amll_ttml".into(),
        format: LyricFormat::Ttml,
        matched_duration: Some(200.0), // 3:20 album edit
        match_score: 960.0,
        title_sim: 1.0,
        artist_sim: 1.0,
        ..Default::default()
    };
    let lrclib_mv = MatchedLyrics {
        raw_lrc: "[00:45.00] MV start".into(),
        duration: 280.0,
        provider: "lrclib_exact".into(),
        format: LyricFormat::Lrc,
        matched_duration: Some(280.0), // 4:40 MV edit matching playing duration!
        match_score: 1120.0,
        title_sim: 1.0,
        artist_sim: 1.0,
        ..Default::default()
    };
    let ne_short_trans = MatchedLyrics {
        raw_lrc: "[00:05.00] orig".into(),
        duration: 200.0,
        provider: "netease".into(),
        format: LyricFormat::Lrc,
        secondary_lrc: Some("[00:05.00] misaligned translation".into()),
        matched_duration: Some(200.0), // 80s shorter than MV -> MUST NOT attach!
        match_score: 760.0,
        ..Default::default()
    };

    let picked = pick_best_from_pool(ProviderPool {
        amll_res: Some(amll_short),
        ex_res: Some(lrclib_mv),
        all_lrclib_candidates: &[],
        ne_res: Some(ne_short_trans),
        qq_res: None,
        kg_res: None,
        all_hyps: &[("Song".into(), "Artist".into())],
        query_tags: &std::collections::HashSet::new(),
        target_dur: Some(281.0),
        duration: 281.0,
        artist_trusted: true,
        expected_lang: ScriptLang::EnglishLatin,
        expected_iso_lang: "en",
        provider_priority: &[],
        allow_reference_fallback: false,
    })
    .expect("should pick duration-matched MV LRC over mismatched AMLL");

    assert_eq!(picked.provider, "lrclib_exact");
    assert_eq!(
        picked.secondary_lrc, None,
        "Must NOT attach 200s translation onto 280s MV track"
    );
}

#[test]
fn test_latin_language_detector_penalizes_english_cover_on_french_song() {
    use crate::providers::metadata::{detect_latin_iso_lang, infer_local_iso_lang};

    assert_eq!(
        infer_local_iso_lang("Indila - Dernière Danse", ScriptLang::EnglishLatin),
        "fr"
    );

    let french_lrc = "\
[00:10.00] Oh ma douce souffrance pourquoi s'acharner tu recommences
[00:16.00] Je ne suis qu'un être sans importance
[00:22.00] Sans lui je suis un peu paro je déambule seule dans le métro
[00:28.00] Une dernière danse pour oublier ma peine immense
[00:34.00] Je veux m'enfuir que tout recommence dans la nuit avec toi";

    let english_cover_lrc = "\
[00:10.00] Oh my sweet suffering why do you keep going on and on
[00:16.00] I'm just a being without importance in this cold world
[00:22.00] Without him I don't know where to go when you are not here
[00:28.00] One last dance to forget all my pain and heartache tonight
[00:34.00] I want to run away so we can start all over again with you";

    assert_eq!(detect_latin_iso_lang(french_lrc), Some("fr"));
    assert_eq!(detect_latin_iso_lang(english_cover_lrc), Some("en"));

    let empty = std::collections::HashSet::new();
    assert_eq!(
        lyric_language_penalty(
            french_lrc,
            "Dernière Danse",
            ScriptLang::EnglishLatin,
            "fr",
            &empty
        ),
        0.0
    );
    let pen = lyric_language_penalty(
        english_cover_lrc,
        "Dernière Danse",
        ScriptLang::EnglishLatin,
        "fr",
        &empty,
    );
    assert!(
        pen >= 480.0,
        "English translation/cover on French song must be heavily penalized, got {pen}"
    );
}

#[test]
fn test_instrumental_placeholder_lrc_rejected_and_full_lyrics_beat_short_snippet() {
    use crate::providers::metadata::{is_placeholder_or_stub_lrc, score_lyric_candidate};

    let placeholder = "[00:00.00] 纯音乐，请欣赏";
    assert!(is_placeholder_or_stub_lrc(placeholder, Some(210.0)));

    let stub = "[00:05.00] Line one\n[00:10.00] Line two";
    assert!(is_placeholder_or_stub_lrc(stub, Some(210.0)));

    let empty = std::collections::HashSet::new();
    assert!(score_lyric_candidate(
        1.0,
        Some(1.0),
        true,
        Some(210.0),
        Some(210.0),
        "Test Song",
        placeholder,
        &empty,
        ScriptLang::Chinese,
        "zh",
    )
    .is_none());

    let short_snippet = (0..6)
        .map(|i| format!("[00:{:02}.00] Short preview lyric line number {}", 5 + i * 5, i + 1))
        .collect::<Vec<_>>()
        .join("\n");
    let full_lrc = (0..32)
        .map(|i| {
            let sec = 8 + i * 6;
            format!(
                "[{:02}:{:02}.00] Full authentic song lyric line number {}",
                sec / 60,
                sec % 60,
                i + 1
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    let snippet_score = score_lyric_candidate(
        1.0,
        Some(1.0),
        true,
        Some(210.0),
        Some(210.0),
        "Test Song",
        &short_snippet,
        &empty,
        ScriptLang::EnglishLatin,
        "en",
    )
    .expect("6-line snippet still parseable but penalized");
    let full_score = score_lyric_candidate(
        1.0,
        Some(1.0),
        true,
        Some(210.0),
        Some(210.0),
        "Test Song",
        &full_lrc,
        &empty,
        ScriptLang::EnglishLatin,
        "en",
    )
    .expect("full 32-line LRC accepted");
    assert!(
        full_score > snippet_score + 300.0,
        "Full LRC ({full_score}) must decisively beat 35s snippet ({snippet_score})"
    );
}

#[test]
fn test_target_duration_prefers_actual_playing_mv_over_studio_catalog() {
    // Playing YouTube MV = 280s, iTunes resolved studio track = 220s -> MUST target 280s!
    assert_eq!(resolve_target_duration(280.0, Some(220.0)), Some(280.0));
    // When media duration is unknown (0s), fall back to catalog duration
    assert_eq!(resolve_target_duration(0.0, Some(220.0)), Some(220.0));
}

#[test]
fn test_pool_consensus_rejects_mismatched_yrc_when_two_peers_agree() {
    let true_lrc = "\
[00:10.00] Walking down the midnight avenue under neon skies
[00:16.00] Shadows dancing softly while the silver moonlight shines
[00:22.00] Every heartbeat echoes through the quiet autumn breeze
[00:28.00] Memories returning like the whisper in the trees";
    let wrong_yrc = "\
[10000,3000](10000,500,0)Completely (10500,500,0)wrong (11000,500,0)unrelated (11500,500,0)beach
[16000,3000](16000,500,0)Tropical (16500,500,0)waves (17000,500,0)under (17500,500,0)palm (18000,500,0)trees";

    let lrclib_hit = MatchedLyrics {
        raw_lrc: true_lrc.into(),
        duration: 210.0,
        provider: "lrclib_exact".into(),
        format: LyricFormat::Lrc,
        matched_duration: Some(210.0),
        matched_title: "Midnight Avenue".into(),
        matched_artist: "Singer".into(),
        match_score: 940.0,
        ..Default::default()
    };
    let qq_hit = MatchedLyrics {
        raw_lrc: true_lrc.into(),
        duration: 210.0,
        provider: "qqmusic".into(),
        format: LyricFormat::Lrc,
        matched_duration: Some(210.0),
        matched_title: "Midnight Avenue".into(),
        matched_artist: "Singer".into(),
        match_score: 930.0,
        ..Default::default()
    };
    // NetEase YRC has higher raw score + 120 YRC format bonus, yet completely wrong body!
    let bad_yrc = MatchedLyrics {
        raw_lrc: wrong_yrc.into(),
        duration: 210.0,
        provider: "netease_yrc".into(),
        format: LyricFormat::Yrc,
        matched_duration: Some(210.0),
        matched_title: "Midnight Avenue".into(),
        matched_artist: "Singer".into(),
        match_score: 960.0,
        ..Default::default()
    };

    let sel = rank_and_pick_from_pool(ProviderPool {
        amll_res: None,
        ex_res: Some(lrclib_hit),
        all_lrclib_candidates: &[],
        ne_res: Some(bad_yrc),
        qq_res: Some(qq_hit),
        kg_res: None,
        all_hyps: &[("Midnight Avenue".into(), "Singer".into())],
        query_tags: &std::collections::HashSet::new(),
        target_dur: Some(210.0),
        duration: 210.0,
        artist_trusted: true,
        expected_lang: ScriptLang::EnglishLatin,
        expected_iso_lang: "en",
        provider_priority: &[],
        allow_reference_fallback: false,
    })
    .expect("should select consensus winner");

    assert_ne!(sel.winner.provider, "netease_yrc");
    assert!(sel.winner.consensus_count >= 1);
    assert!(sel.candidates.len() >= 2);
}

#[test]
fn test_english_titled_vietnamese_song_and_multi_artist_matching() {
    let empty = std::collections::HashSet::new();
    let vn_rap_lyrics = "[00:15.00] Thêm ly macchiato uống sáng cùng cà phê trứng";
    // ASCII title "Breakfast" with unconfirmed ISO lang ("") MUST NOT penalize Vietnamese lyrics!
    assert_eq!(
        lyric_language_penalty(
            vn_rap_lyrics,
            "Breakfast",
            ScriptLang::EnglishLatin,
            "",
            &empty,
        ),
        0.0
    );
    // Explicitly confirmed English track ("en") still penalizes Vietnamese translation/cover
    assert!(
        lyric_language_penalty(
            vn_rap_lyrics,
            "Shape of You",
            ScriptLang::EnglishLatin,
            "en",
            &empty,
        ) >= 450.0
    );

    // Multi-artist comma list matches individual/subset real artists cleanly while rejecting unrelated ones
    assert!(
        crate::providers::artist_similarity("DH, 151 GDucky, Minh", "GDucky") >= 0.70
    );
    assert!(
        crate::providers::artist_similarity("DH, 151 GDucky, Minh", "DH, GDucky") >= 0.85
    );
    assert_eq!(
        crate::providers::artist_similarity("DH, 151 GDucky, Minh", "Dove Cameron"),
        0.0
    );
}

#[test]
fn test_bilingual_vietsub_pipe_prioritizes_native_cjk_song_and_artist() {
    let hyps = generate_query_hypotheses(
        "[Vietsub+Pinyin] Biển, Đảo Và Em - Mã Dã (Crabbit) | 马也_Crabbit - 海屿你",
        "EHPMusicChannel Tiếng Việt",
    );
    assert_eq!(hyps[0].0, "海屿你");
    assert_eq!(hyps[0].1, "马也_Crabbit");
    assert!(is_likely_reup_channel("EHPMusicChannel Tiếng Việt"));

    let ctx = TrackContext {
        video_id: "OmfG5jX1f3g".into(),
        title: "[Vietsub+Pinyin] Biển, Đảo Và Em - Mã Dã (Crabbit) | 马也_Crabbit - 海屿你"
            .into(),
        artist: "EHPMusicChannel Tiếng Việt".into(),
        duration: 245.0,
        ..Default::default()
    };
    let resolved = resolver::resolve_local(&ctx);
    assert_eq!(resolved.canonical_title, "海屿你");
    assert_eq!(resolved.canonical_artist, "马也_Crabbit");
    assert_eq!(resolved.expected_lang, ScriptLang::Chinese);
}

#[test]
fn test_vietnamese_lofi_collab_and_tilde_lyric_quote_cleaned() {
    let hyps = generate_query_hypotheses(
        "Về Quê Ngoại (Lofi Ver.) x Bolero Lofi | Đạt Long Vinh ~ Anh xin mời em đi về miền quê xa lắc lơ...",
        "Bolero Lofi",
    );
    assert_eq!(hyps[0].0, "Về Quê Ngoại");
    assert_eq!(hyps[0].1, "Đạt Long Vinh");
}

#[test]
fn test_override_video_id_isolation_and_txt_duration() {
    let dir = std::env::temp_dir().join(format!("fl_p1_ov_iso_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let sig = "p1_unit_test_iso_artist|p1_unit_test_iso_song";
    let vid = "p1YtIsoVid99";

    // Save Spotify override (empty video_id)
    save_manual_override_for_in(&dir, "", sig, 240.0, "[00:05.00] Spotify line").unwrap();
    assert!(has_manual_override_for_in(&dir, "", sig, 240.0));
    // YouTube video MUST NOT inherit Spotify's override!
    assert!(
        load_manual_override_for_in(&dir, vid, sig, 240.0).is_none(),
        "YouTube video leaked Spotify override!"
    );
    assert!(
        !has_manual_override_for_in(&dir, vid, sig, 240.0),
        "has_manual_override_for leaked Spotify override onto YouTube!"
    );

    // Save YouTube Plain .txt override with 315s duration
    save_manual_override_for_in(&dir, vid, sig, 315.0, "Plain line one\nPlain line two")
        .unwrap();
    let loaded =
        load_manual_override_for_in(&dir, vid, sig, 315.0).expect("load YT plain override");
    assert!(
        (loaded.duration - 315.0).abs() < 0.1,
        "Plain .txt override lost track duration (got {})",
        loaded.duration
    );

    // Clearing YouTube override MUST NOT delete Spotify's override!
    clear_manual_override_for_in(&dir, vid, sig, 240.0);
    assert!(load_manual_override_for_in(&dir, vid, sig, 240.0).is_none());
    assert!(
        load_manual_override_for_in(&dir, "", sig, 240.0).is_some(),
        "Clearing YouTube override deleted Spotify override!"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_legacy_lrc_cache_with_ai_fields_deserializes_cleanly() {
    let legacy = r#"{
        "cachedAtUnix": 2000000000,
        "notFound": false,
        "aiTried": true,
        "matched": {
            "rawLrc": "[00:01.00]Hello world",
            "duration": 180.0,
            "provider": "lrclib_exact",
            "resolvedProviders": ["lrclib", "amll"],
            "resolvedKeywords": ["hello world"],
            "aiReason": "legacy",
            "aiOcrText": "legacy"
        },
        "candidates": []
    }"#;
    let entry: DiskCacheEntry =
        serde_json::from_str(legacy).expect("legacy lrc_cache must deserialize");
    let matched = entry.matched.as_ref().expect("matched present");
    assert_eq!(matched.provider, "lrclib_exact");
    let resaved = serde_json::to_string(&entry).unwrap();
    assert!(!resaved.contains("aiTried"));
    assert!(!resaved.contains("aiReason"));
    assert!(!resaved.contains("resolvedProviders"));
}

#[test]
fn task_2_1_old_manual_override_remains_addressable() {
    let dir = std::env::temp_dir().join(format!("float-lyric-2-1-override-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let old_sig = "demo artist|demo song|v:remix,vinahouse|mix:vinahouse";
    let key = track_offset_key(old_sig, 180.0);
    let path = dir.join(format!("{}.lrc", fnv1a_hex(&key)));
    let fixture = "[00:01.00] Synthetic test entry";
    fs::write(&path, fixture).unwrap();
    let current_sig = track_signature("Demo Song (Vinahouse Remix)", "Demo Artist");
    assert_eq!(current_sig, old_sig);
    let loaded = load_manual_override_for_in(&dir, "", &current_sig, 180.0).unwrap();
    assert_eq!(loaded.raw_lrc, fixture);
    assert!(has_manual_override_for_in(&dir, "", &current_sig, 180.0));
    // An automatic lookup-key upgrade must not modify the old override bytes.
    assert_eq!(fs::read_to_string(&path).unwrap(), fixture);
    fs::remove_file(&path).unwrap();
    fs::remove_dir(&dir).unwrap();
}

#[test]
fn task_2_1_old_negative_cache_does_not_block_new_lookup() {
    let dir = std::env::temp_dir().join(format!("float-lyric-2-1-cache-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let sig = lookup_signature("Demo Track", "Demo Artist");
    let old = format!("v3|r2|{sig}|d12|p1f");
    let new = track_cache_key(&sig, 180.0, ProviderConfig::default());
    let acoustic = track_cache_key(&lookup_signature("Demo Track (Acoustic)", "Demo Artist"), 180.0, ProviderConfig::default());
    let now = 123456;
    let negative = DiskCacheEntry { cached_at_unix: now, not_found: true, matched: None, candidates: Vec::new() };
    let old_path = dir.join(format!("{}.json", fnv1a_hex(&old)));
    fs::write(&old_path, serde_json::to_string(&negative).unwrap()).unwrap();
    assert!(matches!(load_cached_in(&dir, &old, now), CacheLookup::NegativeHit));
    assert!(matches!(load_cached_in(&dir, &new, now), CacheLookup::Miss));
    assert!(matches!(load_cached_in(&dir, &acoustic, now), CacheLookup::Miss));
    // A successful retry writes a new positive entry only for the current version.
    let positive = DiskCacheEntry { cached_at_unix: now, not_found: false, matched: Some(MatchedLyrics { raw_lrc: "[00:01.00] fixture".into(), provider: "fixture".into(), ..Default::default() }), candidates: vec![] };
    let new_path = dir.join(format!("{}.json", fnv1a_hex(&new)));
    fs::write(&new_path, serde_json::to_string(&positive).unwrap()).unwrap();
    assert!(matches!(load_cached_in(&dir, &new, now), CacheLookup::Hit(..)));
    assert!(matches!(load_cached_in(&dir, &acoustic, now), CacheLookup::Miss));
    assert!(old_path.is_file());
    fs::remove_file(old_path).unwrap();
    fs::remove_file(new_path).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn task_2_1_cold_amll_does_not_pin_fallback_in_long_lived_cache() {
    assert!(!can_persist_positive_match(true, false, "lrclib_exact"));
    assert!(!can_persist_positive_match(true, false, "netease_yrc"));
    assert!(can_persist_positive_match(true, true, "lrclib_exact"));
    assert!(can_persist_positive_match(false, false, "lrclib_exact"));
    assert!(can_persist_positive_match(true, false, "amll_ttml"));
}

#[test]
fn milestone2_review_old_policy_cache_does_not_hide_new_version() {
    crate::config::with_temp_app_data_dir("m2r4_cache", |_| {
        let mut ctx = TrackContext {
            title: "Demo Track".into(), artist: "Demo Artist".into(), duration: 180.0,
            manual_override: Some(("Demo Track (Acoustic)".into(), "Demo Artist".into())),
            ..Default::default()
        };
        let config = ProviderConfig::default();
        let key = |ctx: &TrackContext| {
            track_cache_key(&scoped_cache_sig_for_ctx(ctx, &lookup_signature(&ctx.title, &ctx.artist)), ctx.duration, config)
        };
        let current = key(&ctx);
        assert!(current.starts_with("v4|r4|"));
        let old = current.replacen("v4|r4|", "v4|r3|", 1);
        let wrong_version = MatchedLyrics { raw_lrc: "[00:01.00] synthetic".into(), provider: "fixture".into(), ..Default::default() };
        save_cached(&old, &wrong_version, &[]);
        assert!(matches!(load_cached(&old), CacheLookup::Hit(..)));
        assert!(matches!(load_cached(&current), CacheLookup::Miss));
        ctx.manual_override = Some(("Demo Track (Alpha Remix)".into(), "Demo Artist".into()));
        let current_negative = key(&ctx);
        let old_negative = current_negative.replacen("v4|r4|", "v4|r3|", 1);
        save_negative_cache(&old_negative);
        assert!(matches!(load_cached(&old_negative), CacheLookup::NegativeHit));
        assert!(matches!(load_cached(&current_negative), CacheLookup::Miss));
        assert_ne!(current, current_negative);
        // Both prior files are still intact; this is revision isolation, not deletion.
        assert!(matches!(load_cached(&old), CacheLookup::Hit(..)));
    });
}

#[test]
fn warped_override_failure_preserves_existing_file_and_success_replaces_it() {
    use crate::clock::{LyricTimeMap, TimeAnchor};
    use crate::lrc::parse_lrc_full;
    crate::config::with_temp_app_data_dir("t23_override", |_| {
        let sig = "synthetic artist|synthetic track";
        let dur = 100.0;
        let old = "[00:01.00] Previous override";
        save_manual_override_for("", sig, dur, old);
        let path = overrides_dir().join(format!("{}.lrc", fnv1a_hex(&track_offset_key(sig, dur))));
        let before = fs::read(&path).unwrap();
        let s = parse_lrc_full("[00:49.00]<00:49.00>Alpha <00:50.10>bravo<00:51.00>", 100.0);
        let cut = LyricTimeMap {
            anchors: vec![TimeAnchor{media_sec:40.0,lyric_sec:40.0},TimeAnchor{media_sec:50.0,lyric_sec:80.0}],
            ..Default::default()
        };
        assert!(save_warped_override_for("", sig, dur, &s.lines, &s.bubbles, &cut).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        let ambiguous = LyricTimeMap {
            anchors: vec![TimeAnchor{media_sec:30.0,lyric_sec:30.0},TimeAnchor{media_sec:60.0,lyric_sec:30.0}],
            ..Default::default()
        };
        assert!(save_warped_override_for("", sig, dur, &s.lines, &s.bubbles, &ambiguous).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        let saved = save_warped_override_for("", sig, dur, &s.lines, &s.bubbles, &LyricTimeMap::default()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);
    });
}
