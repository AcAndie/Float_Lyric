use super::super::*;

#[test]
fn test_windows_build_supports_process_loopback() {
    assert!(!build_supports_process_loopback(18363));
    assert!(!build_supports_process_loopback(19040));
    assert!(build_supports_process_loopback(19041));
    assert!(build_supports_process_loopback(22631));
    assert!(build_supports_process_loopback(26100));
}

#[test]
fn test_match_audio_session_candidates_strict_isolation() {
    let sessions = vec![
        AudioSessionCandidate {
            pid: 101,
            exe_name: "Spotify.exe".to_string(),
            aumid: Some("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify".to_string()),
            is_active: true,
        },
        AudioSessionCandidate {
            pid: 202,
            exe_name: "Discord.exe".to_string(),
            aumid: None,
            is_active: true,
        },
        AudioSessionCandidate {
            pid: 303,
            exe_name: "Game.exe".to_string(),
            aumid: None,
            is_active: true,
        },
    ];

    // Exact SMTC app match selects Spotify only
    let picked = select_target_session_pid(&sessions, "Spotify.exe", false);
    assert_eq!(picked.map(|(pid, _)| pid), Some(101));

    // UWP/MSIX AUMID match selects Spotify even when app_id is package family form
    let picked_aumid = select_target_session_pid(
        &sessions,
        "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify",
        false,
    );
    assert_eq!(picked_aumid.map(|(pid, _)| pid), Some(101));

    // When target app is NOT present, NEVER pick Discord or Game!
    let only_noise = &sessions[1..];
    assert!(select_target_session_pid(only_noise, "Spotify.exe", false).is_none());

    // Extension-driven playback with empty SMTC app_id picks active browser only, ignoring Discord
    let ext_sessions = vec![
        AudioSessionCandidate {
            pid: 202,
            exe_name: "Discord.exe".to_string(),
            aumid: None,
            is_active: true,
        },
        AudioSessionCandidate {
            pid: 404,
            exe_name: "msedge.exe".to_string(),
            aumid: None,
            is_active: true,
        },
    ];
    let ext_picked = select_target_session_pid(&ext_sessions, "", true);
    assert_eq!(ext_picked.map(|(pid, _)| pid), Some(404));
    assert!(select_target_session_pid(&ext_sessions[..1], "", true).is_none());
}

#[test]
fn test_ext_driving_ignores_stale_non_browser_smtc_app() {
    let sessions = vec![
        AudioSessionCandidate {
            pid: 101,
            exe_name: "Spotify.exe".to_string(),
            aumid: None,
            is_active: false,
        },
        AudioSessionCandidate {
            pid: 102,
            exe_name: "Spotify.exe".to_string(),
            aumid: None,
            is_active: true,
        },
        AudioSessionCandidate {
            pid: 404,
            exe_name: "chrome.exe".to_string(),
            aumid: None,
            is_active: true,
        },
        AudioSessionCandidate {
            pid: 505,
            exe_name: "msedge.exe".to_string(),
            aumid: None,
            is_active: true,
        },
    ];

    // Extension driving YouTube while stale SMTC still reports Spotify.exe -> MUST pick browser, NOT Spotify!
    let picked = select_target_session_pid(&sessions, "Spotify.exe", true);
    assert_eq!(picked.map(|(pid, _)| pid), Some(404));

    // Extension driving YouTube when SMTC names a specific browser -> prefer that browser!
    let picked_edge = select_target_session_pid(&sessions, "msedge.exe", true);
    assert_eq!(picked_edge.map(|(pid, _)| pid), Some(505));
}

#[test]
fn test_activation_params_pinned_on_heap_inside_handler() {
    let pinned = PinnedLoopbackActivation::new(4242);
    let ptr_before = pinned.params_ptr();
    let moved = pinned;
    assert_eq!(
        moved.params_ptr(),
        ptr_before,
        "Heap-allocated activation params must keep stable address across moves"
    );
    unsafe {
        assert_eq!((*moved.params_ptr()).Anonymous.ProcessLoopbackParams.TargetProcessId, 4242);
    }
}

#[test]
fn test_process_exit_handle_and_stale_energy_zeroing() {
    assert!(open_process_sync_handle(0).is_none());
    assert!(open_process_sync_handle(std::process::id()).is_some());
    assert!(!should_zero_stale_energy(100));
    assert!(should_zero_stale_energy(200));
}

#[test]
fn test_plain_pacer_dt_scales_with_playback_rate() {
    assert!((scaled_hop_dt_sec(1.5) - 0.03).abs() < 1e-6);
    assert!((scaled_hop_dt_sec(0.75) - 0.015).abs() < 1e-6);
    assert!((scaled_hop_dt_sec(f64::NAN) - 0.02).abs() < 1e-6);
}
