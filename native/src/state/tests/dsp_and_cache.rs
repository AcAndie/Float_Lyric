use super::super::*;

#[test]
fn test_should_run_audio_dsp_stops_when_paused_hidden_fullscreen_or_manual() {
    let base = DspRunInput {
        prosody_enabled: false,
        auto_sync_with_audio: true,
        auto_sync_with_cc: true,
        is_playing: true,
        playback_stopped: false,
        visible: true,
        fullscreen_hidden: false,
        showcase_active: false,
        is_live_wall_mode: false,
        has_online_lyrics: true,
        ext_has_captions: false,
        has_lines: true,
        has_manual_override: false,
        user_customized_map: false,
        auto_sync_source: crate::clock::AutoSyncSource::None,
        is_plain: false,
        can_learn_words: false,
        word_cache_complete: false,
        ext_driving: false,
        cc_fetch_state: "",
        grace_elapsed_ms: 0,
        media_pos_sec: 1.0,
    };
    let live = DspRunInput {
        prosody_enabled: true,
        is_live_wall_mode: true,
        has_lines: false,
        ..base
    };
    assert!(matches!(
        evaluate_audio_dsp_decision(&live),
        DspRunDecision::Run {
            mode: DspSessionMode::ProsodyOnly { is_speech: true },
            ..
        }
    ));
    for muted in [
        DspRunInput {
            auto_sync_with_audio: false,
            ..live
        },
        DspRunInput {
            visible: false,
            ..live
        },
        DspRunInput {
            is_playing: false,
            ..live
        },
        DspRunInput {
            fullscreen_hidden: true,
            ..live
        },
        DspRunInput {
            prosody_enabled: false,
            ..live
        },
    ] {
        assert_eq!(evaluate_audio_dsp_decision(&muted), DspRunDecision::Stop)
    }
    for (input, speech) in [
        (
            DspRunInput {
                ext_has_captions: true,
                ..base
            },
            true,
        ),
        (
            DspRunInput {
                has_manual_override: true,
                ..base
            },
            false,
        ),
        (
            DspRunInput {
                user_customized_map: true,
                ..base
            },
            false,
        ),
        (
            DspRunInput {
                auto_sync_source: AutoSyncSource::YoutubeCc,
                word_cache_complete: true,
                ..base
            },
            false,
        ),
    ] {
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput {
                prosody_enabled: true,
                ..input
            }),
            DspRunDecision::Run {
                mode: DspSessionMode::ProsodyOnly { is_speech: speech },
                start_in_mid_mode: false
            }
        )
    }

    assert_eq!(
        evaluate_audio_dsp_decision(&base),
        DspRunDecision::Run {
            mode: DspSessionMode::LiveAlignOnly,
            start_in_mid_mode: false
        }
    );

    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput { auto_sync_with_audio: false, ..base }),
        DspRunDecision::Stop
    );
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput { is_playing: false, ..base }),
        DspRunDecision::Stop
    );
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput { visible: false, ..base }),
        DspRunDecision::Stop
    );
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput { fullscreen_hidden: true, ..base }),
        DspRunDecision::Stop
    );
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput { showcase_active: true, ..base }),
        DspRunDecision::Stop
    );
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput { is_live_wall_mode: true, ..base }),
        DspRunDecision::Stop
    );
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput { has_manual_override: true, ..base }),
        DspRunDecision::Stop
    );
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput { user_customized_map: true, ..base }),
        DspRunDecision::Stop
    );
}

#[test]
fn test_should_run_audio_dsp_yields_to_yt_cc_and_defers_during_2500ms_grace() {
    let yt_pending = DspRunInput {
        prosody_enabled: false,
        auto_sync_with_audio: true,
        auto_sync_with_cc: true,
        is_playing: true,
        playback_stopped: false,
        visible: true,
        fullscreen_hidden: false,
        showcase_active: false,
        is_live_wall_mode: false,
        has_online_lyrics: true,
        ext_has_captions: false,
        has_lines: true,
        has_manual_override: false,
        user_customized_map: false,
        auto_sync_source: crate::clock::AutoSyncSource::None,
        is_plain: false,
        can_learn_words: false,
        word_cache_complete: false,
        ext_driving: true,
        cc_fetch_state: "",
        grace_elapsed_ms: 1000,
        media_pos_sec: 1.0,
    };
    assert_eq!(
        evaluate_audio_dsp_decision(&yt_pending),
        DspRunDecision::DeferForCcGrace
    );
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput { grace_elapsed_ms: 2600, ..yt_pending }),
        DspRunDecision::Run {
            mode: DspSessionMode::LiveAlignOnly,
            start_in_mid_mode: false
        }
    );
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput { cc_fetch_state: "none", ..yt_pending }),
        DspRunDecision::Run {
            mode: DspSessionMode::LiveAlignOnly,
            start_in_mid_mode: false
        }
    );
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput { cc_fetch_state: "pot_gated", ..yt_pending }),
        DspRunDecision::Run {
            mode: DspSessionMode::LiveAlignOnly,
            start_in_mid_mode: false
        }
    );

    // Confirmed YT CC alignment -> Stop (yields on both Play #1 and Play #2!)
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput {
            auto_sync_source: crate::clock::AutoSyncSource::YoutubeCc,
            cc_fetch_state: "ok",
            ..yt_pending
        }),
        DspRunDecision::Stop
    );

    // Persisted AudioDsp alignment -> warm-starts in mid-song +-4s mode!
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput {
            auto_sync_source: crate::clock::AutoSyncSource::AudioDsp,
            ext_driving: false,
            ..yt_pending
        }),
        DspRunDecision::Run {
            mode: DspSessionMode::LiveAlignOnly,
            start_in_mid_mode: true
        }
    );
}

#[test]
fn test_toggling_cc_and_audio_sync_never_clobber_each_other() {
    let mut dsp_map = LyricTimeMap {
        offset_ms: -3500,
        ..Default::default()
    };
    dsp_map.set_auto_synced(crate::clock::AutoSyncSource::AudioDsp);
    assert!(!reset_time_map_if_source_matches(
        &mut dsp_map,
        crate::clock::AutoSyncSource::YoutubeCc
    ));
    assert_eq!(dsp_map.offset_ms, -3500);
    assert!(reset_time_map_if_source_matches(
        &mut dsp_map,
        crate::clock::AutoSyncSource::AudioDsp
    ));
    assert!(dsp_map.is_identity());

    let mut cc_map = LyricTimeMap {
        offset_ms: 4200,
        ..Default::default()
    };
    cc_map.set_auto_synced(crate::clock::AutoSyncSource::YoutubeCc);
    assert!(!reset_time_map_if_source_matches(
        &mut cc_map,
        crate::clock::AutoSyncSource::AudioDsp
    ));
    assert_eq!(cc_map.offset_ms, 4200);
    assert!(reset_time_map_if_source_matches(
        &mut cc_map,
        crate::clock::AutoSyncSource::YoutubeCc
    ));
    assert!(cc_map.is_identity());
}

#[test]
fn test_dsp_event_guard_rejects_stale_gen_and_stopped_session() {
    assert!(should_accept_dsp_event(true, true, 5, 5));
    assert!(!should_accept_dsp_event(false, true, 5, 5));
    assert!(!should_accept_dsp_event(true, false, 5, 5));
    assert!(!should_accept_dsp_event(true, true, 6, 5));
}

#[test]
fn test_post_drop_mid_refinement_preserves_session_drop_anchors() {
    let mut persisted = LyricTimeMap::default();
    persisted.set_auto_synced(AutoSyncSource::AudioDsp);
    let mut session = Some(persisted.clone());
    session
        .as_mut()
        .unwrap()
        .add_session_drop_anchor_pair(40.0, 50.0, 40.0);

    apply_dsp_offset_preserving_session_drops(&mut persisted, &mut session, -500);
    assert_eq!(persisted.offset_ms, -500);
    assert!(persisted.anchors.is_empty(), "Persisted map must NEVER carry session drop anchors");
    let sess = session.expect("Session map with DJ-drop anchors must be preserved");
    assert_eq!(sess.offset_ms, -500);
    assert_eq!(sess.anchors.len(), 2);
}

#[test]
fn test_visual_offset_easing_never_rewinds_on_negative_correction() {
    // Negative offset update of -1.0s sets initial visual bias = +1.0s
    let mut bias = 1.0f64;
    let mut media_t = 20.0f64;
    let dt = 1.0 / 60.0;
    let mut prev_eff = media_t + bias;
    for _ in 0..180 {
        media_t += dt;
        bias = advance_visual_offset_bias(bias, dt);
        let eff = media_t + bias;
        assert!(
            eff >= prev_eff - 1e-6,
            "Monotonic visual easing must NEVER rewind backward: prev={prev_eff:.4}, eff={eff:.4}"
        );
        prev_eff = eff;
    }
    assert!(bias.abs() < 0.01, "Bias should converge to 0, got {bias:.4}");
}

#[test]
fn test_plain_upgraded_by_cc_not_reclassified_on_cc_toggle_off() {
    assert!(is_effective_plain(true, false, AutoSyncSource::None));
    assert!(!is_effective_plain(true, true, AutoSyncSource::YoutubeCc));
    // After toggling auto_sync_with_cc OFF, auto_sync_source resets to None,
    // but CC-upgraded lines stay synced (NOT plain)!
    assert!(!is_effective_plain(true, true, AutoSyncSource::None));
}

#[test]
fn test_heuristic_tempo_rate_source_allows_audio_dsp() {
    let mut tm = LyricTimeMap {
        lyric_rate: 1.25,
        ..Default::default()
    };
    tm.set_auto_synced(AutoSyncSource::CrossProvider);
    assert_eq!(tm.effective_auto_sync_source(), AutoSyncSource::CrossProvider);
    assert!(!reset_time_map_if_source_matches(&mut tm, AutoSyncSource::YoutubeCc));
    assert!((tm.lyric_rate - 1.25).abs() < 1e-6);
}

#[test]
fn test_dsp_can_own_status_badge_policy() {
    assert!(dsp_can_own_status_badge(""));
    assert!(dsp_can_own_status_badge("🎧 DSP: đang lắng nghe..."));
    assert!(dsp_can_own_status_badge("Lời thuần (ước lượng thời gian)"));
    assert!(dsp_can_own_status_badge("✓ Đồng thuận 3 nguồn"));
    assert!(!dsp_can_own_status_badge("🎯 Tự căn YT CC (+1.20s · 18 câu)"));
    assert!(!dsp_can_own_status_badge("✓ Khớp chuẩn YT CC (24 câu)"));
    assert!(!dsp_can_own_status_badge("⚠ Bật nút CC trên YouTube 1s để tự căn giờ"));
}

#[test]
fn test_should_run_audio_dsp_runs_word_learn_only_under_yt_cc_until_cache_complete() {
    let base = DspRunInput {
        prosody_enabled: false,
        auto_sync_with_audio: true,
        auto_sync_with_cc: true,
        is_playing: true,
        playback_stopped: false,
        visible: true,
        fullscreen_hidden: false,
        showcase_active: false,
        is_live_wall_mode: false,
        has_online_lyrics: true,
        ext_has_captions: false,
        has_lines: true,
        has_manual_override: false,
        user_customized_map: false,
        auto_sync_source: AutoSyncSource::YoutubeCc,
        is_plain: false,
        can_learn_words: true,
        word_cache_complete: false,
        ext_driving: true,
        cc_fetch_state: "ok",
        grace_elapsed_ms: 0,
        media_pos_sec: 1.0,
    };

    // Role 3: synced line-level LRC under YT CC runs WordLearnOnly until cache complete
    assert_eq!(
        evaluate_audio_dsp_decision(&base),
        DspRunDecision::Run {
            mode: DspSessionMode::WordLearnOnly,
            start_in_mid_mode: true,
        }
    );

    // Once cache is complete -> Stop (0% CPU)
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput {
            word_cache_complete: true,
            ..base
        }),
        DspRunDecision::Stop
    );

    // Native word-level format (TTML/YRC/KRC/Enhanced LRC) under YT CC -> Stop (0% CPU)
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput {
            can_learn_words: false,
            ..base
        }),
        DspRunDecision::Stop
    );

    // Grace window check runs BEFORE Role 1/2/3 when cc_fetch_state is still empty
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput {
            cc_fetch_state: "",
            grace_elapsed_ms: 500,
            ..base
        }),
        DspRunDecision::DeferForCcGrace
    );

    // Without YT CC: incomplete cache -> LiveAlignAndLearn; complete cache -> LiveAlignOnly
    let no_cc = DspRunInput {
        auto_sync_source: AutoSyncSource::None,
        ext_driving: false,
        cc_fetch_state: "",
        ..base
    };
    assert_eq!(
        evaluate_audio_dsp_decision(&no_cc),
        DspRunDecision::Run {
            mode: DspSessionMode::LiveAlignAndLearn,
            start_in_mid_mode: false,
        }
    );
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput {
            word_cache_complete: true,
            ..no_cc
        }),
        DspRunDecision::Run {
            mode: DspSessionMode::LiveAlignOnly,
            start_in_mid_mode: false,
        }
    );

    // Plain lyrics stay on PlainPace even if can_learn_words were somehow true
    assert_eq!(
        evaluate_audio_dsp_decision(&DspRunInput {
            is_plain: true,
            ..no_cc
        }),
        DspRunDecision::Run {
            mode: DspSessionMode::PlainPace,
            start_in_mid_mode: false,
        }
    );
}
