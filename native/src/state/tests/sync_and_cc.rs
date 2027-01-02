use super::super::*;

#[test]
fn test_extract_new_live_caption_words_deduplicates_rolling_lines() {
    let prev = "Indifference is one of the silent";
    let curr = "of the silent killers of success";
    let added = extract_new_live_caption_words(prev, curr);
    assert_eq!(added, vec!["killers", "of", "success"]);

    let same = extract_new_live_caption_words(curr, curr);
    assert!(same.is_empty());

    let fresh = extract_new_live_caption_words(curr, "Completely new sentence");
    assert_eq!(fresh, vec!["Completely", "new", "sentence"]);
}

#[test]
fn test_smtc_preempts_paused_youtube_only_on_different_track() {
    // Active playing YouTube extension keeps priority over SMTC while fresh
    assert!(!should_smtc_preempt_extension(
        true,
        true,
        "imagine dragons|sharks",
        true,
        false,
        "imagine dragons|sharks"
    ));

    // Paused YouTube tab does NOT yield to the SAME track
    assert!(!should_smtc_preempt_extension(
        true,
        false,
        "imagine dragons|sharks",
        true,
        false,
        "imagine dragons|sharks"
    ));

    // Paused YouTube tab yields to a DIFFERENT actively playing SMTC track (e.g. Spotify)
    assert!(should_smtc_preempt_extension(
        true,
        false,
        "youtube|paused song",
        true,
        false,
        "imagine dragons|sharks"
    ));

    // Stale extension (>5.2s) always lets SMTC take over
    assert!(should_smtc_preempt_extension(
        false,
        true,
        "youtube|song",
        true,
        false,
        "youtube|song"
    ));
}

#[test]
fn test_cc_policy_blocks_background_asr_and_buffers_manual_on_music() {
    // Music video: EVEN IF YouTube player had CC toggle left ON, buffer manual CC as fallback
    // so real online synced lyrics ALWAYS win!
    assert_eq!(
        decide_cc_policy(true, false, true),
        CcPolicyDecision::BufferAsFallback
    );
    // Music video: user-enabled ASR buffers as fallback
    assert_eq!(
        decide_cc_policy(true, true, true),
        CcPolicyDecision::BufferAsFallback
    );
    // Music video background proactive ASR (user did NOT turn on CC) -> hidden sync reference only (`Ignore`)
    assert_eq!(
        decide_cc_policy(false, true, true),
        CcPolicyDecision::Ignore
    );
    // Non-music talk/tutorial -> apply immediately
    assert_eq!(
        decide_cc_policy(false, false, false),
        CcPolicyDecision::ApplyImmediately
    );
    // Language mismatch check: French song must REJECT English YT CC fallback!
    assert!(!cc_lang_matches_expected(Some("en"), "fr"));
    assert!(!cc_lang_matches_expected(Some("en-US"), "fr"));
    assert!(cc_lang_matches_expected(Some("fr"), "fr"));
    assert!(cc_lang_matches_expected(Some("fr-FR"), "fr"));
    assert!(cc_lang_matches_expected(Some("en"), ""));
}

#[test]
fn test_spa_stale_title_update_retriggers_even_when_cached_lyrics_loaded() {
    let prev_ctx = TrackContext {
        video_id: "newVid123".into(),
        title: "Old Stale Song".into(),
        ..Default::default()
    };
    let pkt_title_fixed = ExtensionMediaPacket {
        video_id: "newVid123".into(),
        title: "Real New Song - Artist".into(),
        artist: "Channel".into(),
        position: 2.0,
        duration: 210.0,
        playback_rate: 1.0,
        is_playing: true,
        is_stopped: false,
        is_ad: false,
        force_snap: false,
        captured_at_ms: None,
        cc_fetch_state: None,
        captions: None,
        captions_lang: None,
        live_caption_text: None,
        tab_id: None,
        source_site: None,
        description: None,
        keywords: Vec::new(),
        music_attribution: None,
        music_attributions: Vec::new(),
        video_category: None,
        cc_user_enabled: false,
        cc_is_asr: false,
    };
    // Even if the stale title already hit disk cache (`has_online_lyrics == true`), real title MUST retrigger!
    assert_eq!(
        classify_ext_meta_upgrade("Old Stale Song", &prev_ctx, &pkt_title_fixed, true, "Cache"),
        ExtMetaUpgrade::IdentityChanged
    );

    let mut pkt_cid = pkt_title_fixed.clone();
    pkt_cid.title = "Old Stale Song".into();
    pkt_cid.music_attribution = Some(crate::providers::metadata::MusicAttribution {
        track: "你的答案".into(),
        artist: "阿冗".into(),
        album: String::new(),
    });
    assert_eq!(
        classify_ext_meta_upgrade("Old Stale Song", &prev_ctx, &pkt_cid, true, "Tiêu đề"),
        ExtMetaUpgrade::IdentityChanged
    );

    let mut pkt_desc = pkt_title_fixed;
    pkt_desc.title = "Old Stale Song".into();
    pkt_desc.description = Some("Bài hát: 你的答案\nNguyên xướng: 阿冗".into());
    assert_eq!(
        classify_ext_meta_upgrade("Old Stale Song", &prev_ctx, &pkt_desc, false, "Tiêu đề"),
        ExtMetaUpgrade::RichMetaAdded
    );
    // Once Content ID already resolved & loaded lyrics, late description does not re-trigger
    assert_eq!(
        classify_ext_meta_upgrade(
            "Old Stale Song",
            &prev_ctx,
            &pkt_desc,
            true,
            "YouTube Music ID"
        ),
        ExtMetaUpgrade::None
    );
}

#[test]
fn test_ref_cc_upgrade_prefers_manual_over_asr_and_never_downgrades() {
    assert!(should_upgrade_ref_cc(None, "vid1", true, 12));
    let asr_ref = ReferenceCc {
        video_id: "vid1".into(),
        cues: vec![
            YoutubeCaptionCue {
                start_ms: 1000.0,
                duration_ms: 2000.0,
                text: "a".into(),
                segs: vec![],
            };
            12
        ],
        lang: Some("vi".into()),
        is_asr: true,
    };
    // Manual CC upgrades ASR even with fewer cues!
    assert!(should_upgrade_ref_cc(Some(&asr_ref), "vid1", false, 8));
    // Auto-ASR NEVER downgrades existing Manual CC!
    let manual_ref = ReferenceCc {
        is_asr: false,
        ..asr_ref
    };
    assert!(!should_upgrade_ref_cc(Some(&manual_ref), "vid1", true, 50));
    // New video always accepted
    assert!(should_upgrade_ref_cc(Some(&manual_ref), "vid2", true, 10));

    // Same-tier language switch (e.g. 12-cue EN manual -> 8-cue VI manual) must replace ref_cc
    let en_manual = ReferenceCc {
        lang: Some("en".into()),
        ..manual_ref
    };
    let vi_cues = vec![
        YoutubeCaptionCue {
            start_ms: 1000.0,
            duration_ms: 2000.0,
            text: "xin chao".into(),
            segs: vec![],
        };
        8
    ];
    assert!(
        should_replace_ref_cc(Some(&en_manual), "vid1", false, Some("vi"), &vi_cues),
        "same-tier language switch with fewer cues must replace ref_cc"
    );
}

#[test]
fn test_clear_time_anchors_escapes_hybrid_cc_and_worker_none_restores_fallbacks() {
    // Finding #6: reset_track_time_anchors(reset_rate = true) during Hybrid CC must signal online restore
    let mut track = TrackSessionState::new(String::new());
    track.has_online_lyrics = true;
    track.cc_sources = vec![crate::align::LineTimingSource::Fallback];
    track.plain_upgraded_by_cc = true;
    track.last_auto_aligned_key = "cc2|vid|0|h|f".into();
    track.sync_status_badge = "Hybrid CC · 4/10 câu online".into();
    assert!(
        reset_track_time_anchors(&mut track, true),
        "resetting time anchors during Hybrid CC must request restoring online lyrics"
    );
    assert!(track.cc_sources.is_empty());
    assert!(!track.plain_upgraded_by_cc);
    assert!(track.last_auto_aligned_key.is_empty());
    assert!(track.sync_status_badge.is_empty());

    // Finding #7: worker returning None (!force) must still apply cross-provider hint / linear tempo / consensus badge
    let mut t1 = TrackSessionState::new(String::new());
    t1.has_online_lyrics = true;
    t1.candidate_pool = vec![MatchedLyrics {
        consensus_count: 2,
        ..Default::default()
    }];
    let mut hint_map = LyricTimeMap {
        offset_ms: 2500,
        ..Default::default()
    };
    hint_map.set_auto_synced(AutoSyncSource::CrossProvider);
    t1.pending_provider_sync_hint = Some(crate::align::AlignmentResult {
        time_map: hint_map,
        mode: crate::align::SyncMethod::CrossProviderMedian,
        text_overlap_ratio: 1.0,
        matched_lines: 10,
        total_lines: 10,
        median_residual_sec: 0.1,
        summary_label: "🎯 Đồng bộ đa nguồn (+2.5s)".into(),
    });
    apply_worker_none_fallbacks(&mut t1, 200.0, "vid1", true, false);
    assert_eq!(
        t1.current_offset_ms, 2500,
        "cross-provider sync hint must apply when CC worker returns None"
    );
    assert_eq!(t1.sync_status_badge, "🎯 Đồng bộ đa nguồn (+2.5s)");

    let mut t2 = TrackSessionState::new(String::new());
    t2.has_online_lyrics = true;
    t2.is_reference_fallback = true;
    t2.current_version_kind = VersionKind::LinearTempoShift;
    t2.reference_orig_duration = Some(240.0);
    t2.candidate_pool = vec![MatchedLyrics {
        is_reference_fallback: true,
        consensus_count: 1,
        ..Default::default()
    }];
    let toast = apply_worker_none_fallbacks(&mut t2, 200.0, "vid1", true, false);
    assert!(
        (t2.current_time_map.lyric_rate - 1.2).abs() < 0.02,
        "linear tempo shift rate must be estimated when CC worker returns None"
    );
    assert!(toast.is_some());
    assert_eq!(t2.sync_status_badge, "✓ Đồng thuận 2 nguồn");
}

#[test]
fn explicit_reference_speedup_is_not_overridden_by_studio_offset_hint() {
    let mut t = TrackSessionState::new(String::new());
    t.has_online_lyrics = true;
    t.is_reference_fallback = true;
    t.current_version_kind = VersionKind::LinearTempoShift;
    t.reference_orig_duration = Some(240.);
    t.candidate_pool = vec![MatchedLyrics { is_reference_fallback: true, ..Default::default() }];
    let mut map = LyricTimeMap { offset_ms: 1500, ..Default::default() };
    map.set_auto_synced(AutoSyncSource::CrossProvider);
    t.pending_provider_sync_hint = Some(crate::align::AlignmentResult {
        time_map: map,
        mode: crate::align::SyncMethod::CrossProviderMedian,
        text_overlap_ratio: 1., matched_lines: 10, total_lines: 10,
        median_residual_sec: 0.1, summary_label: "synthetic peer offset".into(),
    });
    for _ in 0..2 {
        apply_worker_none_fallbacks(&mut t, 192., "vid", true, false);
        assert_eq!(t.current_time_map.lyric_rate, 1.25);
        assert_eq!(t.current_time_map.offset_ms, 0);
    }
    t.current_time_map = LyricTimeMap::default();
    t.current_time_map.set_auto_synced(AutoSyncSource::YoutubeCc);
    apply_worker_none_fallbacks(&mut t, 192., "vid", true, false);
    assert_eq!(t.current_time_map.lyric_rate, 1.);
    assert_eq!(t.current_time_map.effective_auto_sync_source(), AutoSyncSource::YoutubeCc);
}

#[test]
fn test_looks_like_music_video_word_boundaries_and_non_music_asr_policy() {
    let make_pkt = |title: &str, cat: &str| {
        let pkt = ExtensionMediaPacket {
            video_id: "talkVid12345".into(),
            title: title.into(),
            duration: 900.0,
            video_category: Some(cat.into()),
            ..Default::default()
        };
        let ctx = TrackContext {
            video_id: pkt.video_id.clone(),
            title: pkt.title.clone(),
            duration: pkt.duration,
            video_category: pkt.video_category.clone(),
            ..Default::default()
        };
        (pkt, ctx)
    };

    // Words like "host", "post", "recover", "discover", or " | " / " - " on People & Blogs talks MUST NOT trigger music
    let (p1, c1) = make_pkt("How to host a podcast | Ep. 42", "People & Blogs");
    assert!(!looks_like_music_video(&p1, &c1));

    let (p2, c2) = make_pkt("How to recover deleted files - Full Guide", "People & Blogs");
    assert!(!looks_like_music_video(&p2, &c2));

    let (p3, c3) = make_pkt("Most popular ghost stories", "Entertainment");
    assert!(!looks_like_music_video(&p3, &c3));

    // Real OST / Cover / Music still detected
    let (p4, c4) = make_pkt("Die With A Smile (Acoustic Cover)", "Entertainment");
    assert!(looks_like_music_video(&p4, &c4));
    let (p5, c5) = make_pkt("Goblin OST - Stay With Me", "Entertainment");
    assert!(looks_like_music_video(&p5, &c5));

    // Non-music spoken video with Auto-ASR applies immediately in Tier 1
    assert_eq!(
        decide_cc_policy(false, true, false),
        CcPolicyDecision::ApplyImmediately
    );

    // `browser_bg_protected` keeps protecting the SAME browser song, but releases on a different site/song!
    assert!(should_keep_browser_bg_protection(
        true,
        true,
        true,
        false,
        false,
        "sontung|lactroi",
        "Lạc Trôi - Sơn Tùng M-TP",
        "sontung|lactroi",
        "Lạc Trôi - Sơn Tùng M-TP"
    ));
    assert!(!should_keep_browser_bg_protection(
        true,
        true,
        true,
        false,
        false,
        "sontung|lactroi",
        "Lạc Trôi - Sơn Tùng M-TP",
        "theweeknd|blindinglights",
        "Blinding Lights - The Weeknd"
    ));
}

#[test]
fn test_diagnostics_redacts_urls_and_tokens() {
    let sample = "Error calling https://admin:secret@proxy.local/v1?api_key=AIzaSy1234567890abcd&token=tok999\nHeader: Bearer sk-live-1234567890abcdef";
    let redacted = logger::redact_sensitive(sample);
    assert!(!redacted.contains("admin:secret"));
    assert!(!redacted.contains("AIzaSy1234567890abcd"));
    assert!(!redacted.contains("tok999"));
    assert!(!redacted.contains("sk-live-1234567890abcdef"));
    assert!(redacted.contains("[REDACTED]"));
}

#[test]
fn test_h12_duration_zero_to_known_reloads_offset_and_override_without_clobbering_manual() {
    crate::config::with_temp_app_data_dir("t14_dur_zero", |_tmp| {
        assert!(did_duration_become_known(0.0, 215.0));
        assert!(!did_duration_become_known(210.0, 215.0));
        assert!(!did_duration_become_known(0.0, 3.0));

        let mut cfg = AppConfig::default();
        let mut saved_map = LyricTimeMap::default();
        saved_map.set_offset_ms(-1400);
        cfg.set_track_time_map("artist|track", 215.0, &saved_map);
        save_manual_override_for("", "artist|track", 215.0, "[00:10.00] Saved override line");

        // Initial snapshot arrived with duration=0 -> bucket d0 missed saved offset & override
        let mut track = TrackSessionState::new(String::new());
        track.title = "Track".into();
        track.artist = "Artist".into();
        track.sig = "artist|track".into();
        track.ctx.title = "Track".into();
        track.ctx.duration = 0.0;
        assert!(cfg.get_track_time_map("artist|track", 0.0).is_identity());
        assert!(!has_manual_override_for("", "artist|track", 0.0));

        // 100ms later duration becomes 215.0 -> reloads saved offset & override & requests lookup!
        let should_relookup = apply_duration_became_known(&mut track, &cfg, "", 215.0);
        assert!(should_relookup);
        assert!(track.has_manual_override);
        assert_eq!(track.current_offset_ms, -1400);
        assert_eq!(track.current_time_map.offset_ms, -1400);
        assert!((track.ctx.duration - 215.0).abs() < 1e-6);

        // If user ALREADY manually edited offset before duration arrived, do NOT clobber their edit!
        let mut track2 = TrackSessionState::new(String::new());
        track2.sig = "artist|track".into();
        track2.ctx.title = "Track".into();
        track2.has_online_lyrics = true;
        track2.current_time_map.set_offset_ms(600);
        track2.current_offset_ms = 600;
        let _ = apply_duration_became_known(&mut track2, &cfg, "", 215.0);
        assert_eq!(track2.current_offset_ms, 600, "User manual offset must not be overwritten");
    });
}

#[test]
fn test_h1_stale_ext_watchdog_clears_dead_paused_tab_but_keeps_live_smtc_browser_pause() {
    let browser_paused = SmtcSnapshot {
        title: "Song".into(),
        artist: "Artist".into(),
        album: String::new(),
        source_app_id: "chrome.exe".into(),
        is_playing: false,
        is_stopped: false,
        position: 40.0,
        duration: 200.0,
        playback_rate: 1.0,
        last_updated_unix_ms: 0,
    };
    let browser_stopped = SmtcSnapshot {
        is_stopped: true,
        ..browser_paused.clone()
    };
    let spotify_paused = SmtcSnapshot {
        source_app_id: "Spotify.exe".into(),
        ..browser_paused.clone()
    };

    // Dead paused browser tab (browser closed / crashed -> SMTC None or stopped) MUST clear!
    let sig = track_signature("Song", "Artist");
    assert!(should_clear_stale_ext_session(false, &sig, None));
    assert!(should_clear_stale_ext_session(false, &sig, Some(&browser_stopped)));
    assert!(should_clear_stale_ext_session(false, &sig, Some(&spotify_paused)));
    // Playing tab whose watchdog expired MUST clear!
    assert!(should_clear_stale_ext_session(true, &sig, Some(&browser_paused)));
    // Live throttled background paused browser tab (SMTC still shows browser Paused) stays intact
    assert!(!should_clear_stale_ext_session(false, &sig, Some(&browser_paused)));
    assert!(should_clear_stale_ext_session(false, "different-track", Some(&browser_paused)));
}

#[test]
fn test_paused_extension_keepalive_cannot_reclaim_playing_smtc_source() {
    let mut source = SourceArbitrationState::new();
    source.latest_smtc_snapshot = Some(SmtcSnapshot {
        title: "Other track".into(), artist: "Artist".into(), album: String::new(),
        source_app_id: "Spotify.exe".into(), is_playing: true, is_stopped: false,
        position: 25.0, duration: 200.0, playback_rate: 1.0, last_updated_unix_ms: 0,
    });
    let mut packet = ExtensionMediaPacket {
        video_id: "abcdefghijk".into(), title: "Browser song".into(), ..Default::default()
    };
    assert!(should_ignore_inactive_extension(&source, &packet));
    packet.is_ad = true;
    assert!(should_ignore_inactive_extension(&source, &packet));
    packet.is_ad = false;
    packet.is_playing = true;
    assert!(!should_ignore_inactive_extension(&source, &packet));
    packet.is_playing = false;
    source.ext_driving = true;
    assert!(!should_ignore_inactive_extension(&source, &packet));
}
