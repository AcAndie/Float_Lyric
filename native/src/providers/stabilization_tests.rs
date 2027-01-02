use super::metadata::{MusicAttribution, TrackContext};
use super::*;
use std::io::Cursor;

#[test]
fn same_normalization_for_lookup_index_and_scoring() {
    let nfc = "L\u{1ea1}c Tr\u{00f4}i";
    let nfd = "La\u{0323}c Tro\u{0302}i";
    assert_eq!(normalize_metadata(nfc), normalize_metadata(nfd));
    assert_eq!(token_similarity(nfc, "Lac Troi"), 1.0);
    assert_eq!(token_similarity(nfd, nfc), 1.0);
    assert_eq!(
        token_similarity("\u{ff12}\u{ff10}\u{ff10}\u{ff12}", "2002"),
        1.0
    );
    assert_eq!(token_similarity("\u{30ab}\u{3099}", "\u{30ac}"), 1.0);
    assert_eq!(token_similarity("\u{0130}stanbul", "Istanbul"), 1.0);
    assert_eq!(
        metadata::detect_script_lang(nfc),
        metadata::detect_script_lang(nfd)
    );
    let escaped = r#"{"rawLyricFile":"synthetic.ttml","metadata":{"musicName":"La\u0323c Tro\u0302i","artists":"Demo Artist"}}"#;
    let hit = amll::stream_find_best_amll_in_reader(
        Cursor::new(escaped),
        &[(nfc.into(), "Demo Artist".into())],
        &HashSet::new(),
    )
    .unwrap();
    assert_eq!(
        hit.music_name, nfd,
        "Lookup normalization must not rewrite display metadata"
    );
    let ascii =
        r#"{"rawLyricFile":"numeric.ttml","metadata":{"musicName":"7","artists":"Demo Artist"}}"#;
    assert!(amll::stream_find_best_amll_in_reader(
        Cursor::new(ascii),
        &[("7".into(), "Demo Artist".into())],
        &HashSet::new()
    )
    .is_some());
    assert!(amll::stream_find_best_amll_in_reader(
        Cursor::new(ascii),
        &[("8".into(), "Demo Artist".into())],
        &HashSet::new()
    )
    .is_none());
}

#[test]
fn version_tags_and_reference_policy() {
    assert!(detect_version_tags("Demo Song (Original Version)").is_empty());
    assert!(detect_version_tags("Demo Song (Original Mix)").is_empty());
    assert!(detect_version_tags("Demo Song - Live | Demo Album").contains("live"));
    assert!(detect_version_tags("Demo Song (\u{ff24}\u{ff2a} Snake)").is_empty());
    let acoustic = detect_version_tags("Demo Song (Acoustic)");
    let remix = detect_version_tags("Demo Song (Remix)");
    let speed = detect_version_tags("Demo Song (Speed Up Ver)");
    assert!(!version_candidate_compatible(
        "Demo Song (Acoustic)",
        &HashSet::new(),
        true
    ));
    assert!(version_candidate_compatible("Demo Song", &acoustic, true));
    assert!(is_version_mismatch("Demo Song", &acoustic));
    assert!(!version_candidate_compatible(
        "Demo Song (Remix)",
        &acoustic,
        true
    ));
    assert!(!version_candidate_compatible(
        "Demo Song (Acoustic Remix)",
        &remix,
        true
    ));
    assert!(version_candidate_compatible(
        "Demo Song (Sped Up)",
        &speed,
        false
    ));
    assert_eq!(
        detect_version_tags("Demo Song (Vinahouse)"),
        detect_version_tags("Demo Song (Remix Vinahouse)")
    );
    for label in [
        "Vinahouse Remix",
        "Remix Vinahouse",
        "Club Remix",
        "EDM Remix",
        "Speed Up Remix",
    ] {
        assert_eq!(
            named_remix_descriptor(&format!("Demo Song ({label})")),
            None,
            "{label}"
        );
    }
    assert_eq!(
        named_remix_descriptor("Demo Song (Alpha Remix)").as_deref(),
        Some("alpha")
    );
    assert_eq!(
        named_remix_descriptor("Demo Song (Remix by Alpha)").as_deref(),
        Some("alpha")
    );
    assert!(matches_named_remix("Demo Song (Remix by Alpha)", "alpha"));
    assert!(conflicts_named_remix(
        "Demo Song (Beta Remix)",
        Some("alpha")
    ));
    assert!(!conflicts_named_remix("Demo Song", Some("alpha")));
    let plan = generate_search_plan("Demo Song - Acoustic", "Demo Artist");
    assert_eq!(
        plan.base_hyps[0],
        ("Demo Song".into(), "Demo Artist".into())
    );
    assert!(plan.query_tags.contains("acoustic"));
}

#[test]
fn automatic_cache_uses_corrected_identity_without_rekeying_user_storage() {
    let mut keys = HashSet::new();
    for title in [
        "Demo Song",
        "Demo Song (Acoustic)",
        "Demo Song (Remix)",
        "Demo Song (Alpha Remix)",
        "Demo Song (Beta Remix)",
        "Demo Song (Speed Up)",
    ] {
        assert!(keys.insert(track_cache_key(
            &lookup_signature(title, "Demo Artist"),
            180.0,
            ProviderConfig::default()
        )));
    }
    assert_eq!(
        track_signature("Demo Song (Vinahouse Remix)", "Demo Artist"),
        "demo artist|demo song|v:remix,vinahouse|mix:vinahouse"
    );
    assert_eq!(
        lookup_signature("Demo Song (Vinahouse Remix)", "Demo Artist"),
        lookup_signature("Demo Song (Remix Vinahouse)", "Demo Artist")
    );
    let sig = lookup_signature("Demo Song", "Demo Artist");
    assert_ne!(
        crate::config::fnv1a_hex(&track_cache_key(&sig, 180.0, ProviderConfig::default())),
        crate::config::fnv1a_hex(&format!("v3|r2|{sig}|d12|p1f"))
    );
    assert_eq!(
        lookup_signature("Demo Artist - 2002", "Demo Artist"),
        "demo artist|2002"
    );
    assert_eq!(
        lookup_signature("Demo Song (Acoustic)", "Demo Artist"),
        lookup_signature("Demo Song \u{ff08}Acoustic\u{ff09}", "Demo Artist")
    );
    assert_ne!(
        lookup_signature("Demo Artist - 2002", "Demo Artist"),
        lookup_signature("Demo Artist - 22", "Demo Artist")
    );
}

#[test]
fn incomplete_download_is_not_a_negative_and_next_attempt_is_independent() {
    let mut first = LookupCompletion::new();
    first.record(true); // search received a valid result
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    // A deterministic in-memory timeout, without contacting a live music endpoint.
    let timed = runtime.block_on(async {
        tokio::time::timeout(
            std::time::Duration::from_millis(1),
            std::future::pending::<bool>(),
        )
        .await
    });
    assert!(timed.is_err());
    first.record(timed.unwrap_or(false));
    first.record(false); // second request rate limited
    first.record(true); // another response did arrive, but no accepted match
    assert!(!first.is_complete());
    let mut retry = LookupCompletion::new();
    retry.record(true);
    retry.record(true);
    assert!(retry.is_complete()); // retry can accept a valid result; no sticky failure
    assert!(LookupCompletion::new().is_complete()); // fully ranked empty result is definitive
}

#[test]
fn milestone2_review_explicit_manual_acoustic_version() {
    let ctx = TrackContext {
        title: "Demo Song".into(),
        artist: "Demo Artist".into(),
        manual_override: Some(("Demo Song (Acoustic)".into(), "Demo Artist".into())),
        ..Default::default()
    };
    let r = resolver::resolve_local(&ctx);
    assert!(
        r.query_tags.contains("acoustic"),
        "manual alternate must not be filtered as a different version; got {:?}",
        r.query_tags
    );
    assert_eq!(r.version_kind, VersionKind::StructuralRemix);
    assert!(version_candidate_compatible(
        "Demo Song (Acoustic)",
        &r.query_tags,
        false
    ));
    assert!(is_version_mismatch("Demo Song", &r.query_tags));
    assert!(!version_candidate_compatible(
        "Demo Song (Remix)",
        &r.query_tags,
        true
    ));
}

#[test]
fn milestone2_review_content_id_acoustic_version() {
    let ctx = TrackContext {
        title: "Demo Song".into(),
        artist: "Demo Artist".into(),
        music_attribution: Some(MusicAttribution {
            track: "Demo Song (Acoustic)".into(),
            artist: "Demo Artist".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let r = resolver::resolve_local(&ctx);
    assert!(
        r.query_tags.contains("acoustic"),
        "authoritative alternate must not be filtered as a different version; got {:?}",
        r.query_tags
    );
    assert_eq!(r.version_kind, VersionKind::StructuralRemix);
    assert!(r
        .remix_hyps
        .iter()
        .any(|(t, _)| detect_version_tags(t).contains("acoustic")));
}

#[test]
fn milestone2_review_different_named_remix_with_shared_suffix() {
    assert!(
        conflicts_named_remix("Demo Song (Beta Alpha Remix)", Some("alpha")),
        "a different explicit remixer name must not match merely by sharing a suffix"
    );
    assert!(conflicts_named_remix(
        "Demo Song (Remix by Alpha Beta)",
        Some("alpha")
    ));
    assert!(conflicts_named_remix(
        "Demo Song - Beta Alpha Remix | Album (Alpha Remix)",
        Some("alpha")
    ));
    assert!(
        !matches_named_remix("Demo Song Alpha Remix", "alpha"),
        "No explicit boundary: cannot prove exact named version"
    );
    assert!(!matches_named_remix("Demo Song (Club Remix)", "alpha"));
    assert!(matches_named_remix("Demo Song (Remix by ALPHA)", "Alpha"));
    assert!(matches_named_remix("Demo Song - Alpha Remix", "alpha"));
    assert!(matches_named_remix(
        "Demo Song | DJ Alpha Remix",
        "dj alpha"
    ));
    assert!(matches_named_remix(
        "Demo Song (\u{ff21}lpha Remix)",
        "alpha"
    ));
}

#[test]
fn milestone2_review_manual_version_precedence_preserves_explicit_and_inherited_versions() {
    let mut ctx = TrackContext {
        title: "Wrong Title (Beta Alpha Remix)".into(),
        artist: "Wrong Artist".into(),
        manual_override: Some(("Demo Song (Acoustic)".into(), "Demo Artist".into())),
        ..Default::default()
    };
    let acoustic = resolver::resolve_local(&ctx);
    assert_eq!(acoustic.query_tags, HashSet::from(["acoustic"]));
    assert!(acoustic.requested_remix.is_none());
    assert!(!acoustic
        .remix_hyps
        .iter()
        .any(|(t, _)| detect_version_tags(t).contains("remix")));
    ctx.manual_override = Some(("Demo Song".into(), "Demo Artist".into()));
    let inherited = resolver::resolve_local(&ctx);
    assert_eq!(inherited.query_tags, HashSet::from(["remix"]));
    assert_eq!(inherited.requested_remix.as_deref(), Some("beta alpha"));
    assert!(inherited.remix_hyps[0].0.starts_with("Demo Song"));
    assert!(matches_named_remix(
        &inherited.remix_hyps[0].0,
        "beta alpha"
    ));
    assert_eq!(inherited.remix_hyps[0].1, "Demo Artist");
    ctx.manual_override = Some(("Demo Song (Original Mix)".into(), "Demo Artist".into()));
    let original = resolver::resolve_local(&ctx);
    assert!(original.query_tags.is_empty());
    assert_eq!(original.version_kind, VersionKind::Original);
    assert!(original.requested_remix.is_none() && original.remix_hyps.is_empty());
    assert!(!has_explicit_original_marker("Original"));
    assert_ne!(
        lookup_signature("Demo Song", "Demo Artist"),
        lookup_signature("Demo Song (Original Mix)", "Demo Artist")
    );
}

#[test]
fn milestone2_review_attribution_version_respects_video_version_and_conflict() {
    let mut ctx = TrackContext {
        title: "Demo Song".into(),
        artist: "Demo Artist".into(),
        music_attribution: Some(MusicAttribution {
            track: "Demo Song (Beta Alpha Remix)".into(),
            artist: "Demo Artist".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let r = resolver::resolve_local(&ctx);
    assert_eq!(r.resolve_source, "YouTube Music ID");
    assert_eq!(r.query_tags, HashSet::from(["remix"]));
    assert_eq!(r.requested_remix.as_deref(), Some("beta alpha"));
    ctx.title = "Demo Song (Alpha Remix)".into();
    ctx.music_attribution.as_mut().unwrap().track = "Demo Song (Acoustic)".into();
    let r = resolver::resolve_local(&ctx);
    assert_eq!(r.query_tags, HashSet::from(["remix"]));
    assert_eq!(r.requested_remix.as_deref(), Some("alpha"));
    ctx.title = "Demo Song (Original Version)".into();
    let r = resolver::resolve_local(&ctx);
    assert!(r.query_tags.is_empty());
    assert_eq!(r.version_kind, VersionKind::Original);
    ctx.title = "Demo Artist - Different Title".into();
    ctx.music_attribution.as_mut().unwrap().track =
        "Completely Other Song (Beta Alpha Remix)".into();
    let r = resolver::resolve_local(&ctx);
    assert_ne!(r.resolve_source, "YouTube Music ID");
    assert!(r.query_tags.is_empty() && r.requested_remix.is_none());
}
