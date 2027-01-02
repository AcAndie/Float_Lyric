//! Caption eligibility, reference upgrades and fallback application.

use super::*;

/// Extracts only the newly appended trailing words from rolling 2-line YouTube DOM captions
/// by finding the longest case-insensitive suffix/prefix word overlap.
pub(super) fn extract_new_live_caption_words(prev: &str, curr: &str) -> Vec<String> {
    let curr_words = split_line_into_words(curr);
    if curr_words.is_empty() {
        return Vec::new();
    }
    let prev_words = split_line_into_words(prev);
    if prev_words.is_empty() {
        return curr_words;
    }

    let max_overlap = prev_words.len().min(curr_words.len());
    for overlap in (1..=max_overlap).rev() {
        let matched = prev_words[prev_words.len() - overlap..]
            .iter()
            .zip(&curr_words[..overlap])
            .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if matched {
            return curr_words[overlap..].to_vec();
        }
    }
    curr_words
}

/// Pure helper deciding whether incoming CC should replace an existing `ReferenceCc` for the same video.
pub(super) fn should_upgrade_ref_cc(
    existing: Option<&ReferenceCc>,
    video_id: &str,
    incoming_is_asr: bool,
    incoming_len: usize,
) -> bool {
    if incoming_len == 0 || video_id.is_empty() {
        return false;
    }
    match existing {
        None => true,
        Some(cur) if cur.video_id != video_id => true,
        // Manual CC ALWAYS upgrades Auto-ASR!
        Some(cur) if cur.is_asr && !incoming_is_asr => true,
        // Never downgrade Manual CC back to Auto-ASR
        Some(cur) if !cur.is_asr && incoming_is_asr => false,
        // Same tier: upgrade if substantially more cues arrived
        Some(cur) => incoming_len > cur.cues.len() + 3,
    }
}

pub(crate) fn should_replace_ref_cc(
    existing: Option<&ReferenceCc>,
    video_id: &str,
    incoming_is_asr: bool,
    incoming_lang: Option<&str>,
    incoming_cues: &[YoutubeCaptionCue],
) -> bool {
    should_upgrade_ref_cc(existing, video_id, incoming_is_asr, incoming_cues.len())
        || existing.is_some_and(|old| {
            old.video_id == video_id
                && old.is_asr == incoming_is_asr
                && (old.lang.as_deref() != incoming_lang || incoming_cues.len() >= old.cues.len())
                && alignment::fingerprint(&old.cues, old.lang.as_deref(), old.is_asr)
                    != alignment::fingerprint(incoming_cues, incoming_lang, incoming_is_asr)
        })
}

/// Returns true when incoming YouTube CC fallback cues should immediately replace displayed fallback captions.
pub(crate) fn should_apply_fallback_cc_immediately(
    bubbles_empty: bool,
    ext_has_captions: bool,
    has_online_lyrics: bool,
    lookup_in_flight: bool,
) -> bool {
    !has_online_lyrics && !lookup_in_flight && (bubbles_empty || ext_has_captions)
}

pub(crate) fn apply_worker_none_fallbacks(
    track: &mut TrackSessionState,
    duration: f64,
    last_ext_video_id: &str,
    auto_sync_with_cc: bool,
    force: bool,
) -> Option<String> {
    if force
        || !track.has_online_lyrics
        || track.candidate_pool.is_empty()
        || track.has_manual_override
        || track.current_time_map.is_user_customized()
        || track.drift_warning.is_some()
    {
        return None;
    }
    let active_cand = &track.candidate_pool[track.active_candidate_idx];
    if active_cand.is_plain {
        track.sync_status_badge = "Lời thuần (ước lượng thời gian)".into();
        return None;
    }
    let source = track.current_time_map.effective_auto_sync_source();
    // A verified media-domain map may be identity (e.g. Hybrid). Never apply a
    // studio-to-studio offset or a duration ratio on top of a CC or DSP lock.
    if matches!(source, AutoSyncSource::YoutubeCc | AutoSyncSource::AudioDsp) {
        return None;
    }
    let estimated_rate = if track.is_reference_fallback
        && track.current_version_kind == VersionKind::LinearTempoShift
    {
        track.reference_orig_duration
            .and_then(|od| LyricTimeMap::estimate_linear_tempo_rate(od, duration))
    } else {
        None
    };
    // Peer offsets describe the reference studio clock, not the speed-shifted video.
    // An explicit linear edit with known reference duration takes precedence.
    if let Some(hint) = track.pending_provider_sync_hint.clone().filter(|_| estimated_rate.is_none()) {
        track.current_time_map = hint.time_map;
        track.current_offset_ms = track.current_time_map.offset_ms;
        track.sync_status_badge = hint.summary_label;
        return None;
    }
    if active_cand.consensus_count >= 1 {
        track.sync_status_badge =
            format!("✓ Đồng thuận {} nguồn", active_cand.consensus_count + 1);
    } else if !last_ext_video_id.is_empty()
        && auto_sync_with_cc
        && track.cc_fetch_state == "pot_gated"
        && track.ref_cc.is_none()
    {
        track.sync_status_badge = "⚠ Bật nút CC trên YouTube 1s để tự căn giờ".to_string();
    } else if !track.sync_status_badge.starts_with("CC chưa đủ tin cậy") {
        track.sync_status_badge.clear();
    }
    if track.is_reference_fallback && track.current_time_map.is_identity() {
        if track.current_version_kind == VersionKind::LinearTempoShift {
            if let Some(auto_rate) = estimated_rate {
                track.current_time_map.lyric_rate = LyricTimeMap::sanitize_lyric_rate(auto_rate);
                track
                    .current_time_map
                    .set_auto_synced(AutoSyncSource::CrossProvider);
                return Some(format!(
                    "Tự chỉnh nhịp Speed Up/Slowed: {:.2}x (Ctrl+Alt+T để neo)",
                    auto_rate
                ));
            }
        } else if track.current_time_map.anchors.is_empty()
            && (track.current_time_map.lyric_rate - 1.0).abs() < 0.01
        {
            return Some(
                "Đang dùng lời gốc cho Remix · Bấm Ctrl+Alt+T hoặc Popup để neo nhịp".to_string(),
            );
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CcPolicyDecision {
    ApplyImmediately,
    BufferAsFallback,
    Ignore,
}

fn has_ascii_word(haystack_lower: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = haystack_lower[start..].find(word) {
        let pos = start + rel;
        let end = pos + word.len();
        let left_ok = pos == 0
            || !haystack_lower[..pos]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let right_ok = end == haystack_lower.len()
            || !haystack_lower[end..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
        if left_ok && right_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

pub(super) fn looks_like_music_video(pkt: &ExtensionMediaPacket, ctx: &TrackContext) -> bool {
    if pkt.video_id.starts_with("ytm:") || pkt.video_id.starts_with("yttrk:") {
        return true;
    }
    if ctx.music_attribution.is_some() || !ctx.music_attributions.is_empty() {
        return true;
    }
    let cat_lower = ctx
        .video_category
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if cat_lower == "music" {
        return true;
    }
    // Explicitly non-music YouTube categories (talks, tutorials, news, gaming, tech...)
    if matches!(
        cat_lower.as_str(),
        "education"
            | "science & technology"
            | "news & politics"
            | "howto & style"
            | "gaming"
            | "sports"
            | "autos & vehicles"
            | "pets & animals"
            | "nonprofits & activism"
    ) {
        return false;
    }
    if pkt
        .source_site
        .as_deref()
        .is_some_and(|s| s.contains("music.youtube"))
    {
        return true;
    }
    // If VIDEO_META hasn't delivered category yet on a song-length video (<= 9 min),
    // treat as potential music so YouTube CC never preempts online lyric lookup prematurely!
    if ctx.video_category.is_none() && ctx.duration > 30.0 && ctx.duration <= 540.0 {
        return true;
    }
    let lower = ctx.title.to_lowercase();
    let has_explicit_music_cue = has_ascii_word(&lower, "mv")
        || has_ascii_word(&lower, "lyric")
        || has_ascii_word(&lower, "lyrics")
        || has_ascii_word(&lower, "vietsub")
        || has_ascii_word(&lower, "remix")
        || has_ascii_word(&lower, "cover")
        || has_ascii_word(&lower, "ost")
        || has_ascii_word(&lower, "karaoke")
        || has_ascii_word(&lower, "acoustic")
        || has_ascii_word(&lower, "lofi")
        || has_ascii_word(&lower, "nightcore")
        || has_ascii_word(&lower, "vinahouse")
        || has_ascii_word(&lower, "official audio")
        || has_ascii_word(&lower, "official video")
        || lower.contains("nhạc")
        || ctx.title.contains('「')
        || ctx.title.contains('『')
        || ctx.title.contains('《');
    if has_explicit_music_cue {
        return true;
    }
    // Generic separators (" - " / " | ") only imply a song when the category isn't a talk/vlog/entertainment category
    // and duration is song-like (<= 9 min), so podcasts like "How to host a podcast | Ep. 42" stay non-music!
    let is_ambiguous_non_music_cat = matches!(
        cat_lower.as_str(),
        "people & blogs" | "entertainment" | "comedy" | "film & animation"
    );
    !is_ambiguous_non_music_cat
        && ctx.duration <= 540.0
        && (lower.contains(" - ") || lower.contains(" | "))
}

/// Decides how incoming YouTube captions should interact with online synced lyrics:
/// - Music videos -> NEVER cancel/overwrite online synced lyrics!
///   * Background proactive ASR (`!cc_user_enabled`) -> keep hidden in `ref_cc` for auto-sync only (`Ignore`).
///   * Manual CC OR user-enabled CC (`cc_user_enabled`) -> buffer as fallback (`BufferAsFallback`) so
///     online lyrics ALWAYS win if found, and if no online lyrics exist, YouTube CC displays immediately!
/// - Non-music spoken videos (talks/podcasts/tutorials) -> apply immediately in Tier 1 (both Manual CC & Auto-ASR).
pub(super) fn decide_cc_policy(cc_user_enabled: bool, cc_is_asr: bool, is_music: bool) -> CcPolicyDecision {
    if is_music {
        if cc_is_asr && !cc_user_enabled {
            CcPolicyDecision::Ignore
        } else {
            CcPolicyDecision::BufferAsFallback
        }
    } else {
        CcPolicyDecision::ApplyImmediately
    }
}

/// Checks whether a YouTube CC language code (e.g. `"en"`, `"en-US"`) conflicts with the
/// expected song language (e.g. `"fr"` from resolved metadata). Returns `false` if they conflict!
pub(super) fn cc_lang_matches_expected(cc_lang: Option<&str>, expected_iso_lang: &str) -> bool {
    let exp = expected_iso_lang.trim().to_ascii_lowercase();
    if exp.is_empty() {
        return true;
    }
    let Some(raw_cc) = cc_lang.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let cc_prefix = raw_cc
        .to_ascii_lowercase()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_string();
    if cc_prefix.is_empty() {
        return true;
    }
    cc_prefix == exp
}

impl AppState {
    pub(super) fn set_active_caption_video(&self, video_id: &str) {
        if let Ok(mut guard) = self.active_caption_video.lock() {
            guard.clear();
            guard.push_str(video_id);
        }
    }

    pub(super) fn set_preferred_cc_lang(&self, video_id: &str, iso_lang: &str) {
        if let Ok(mut guard) = self.preferred_cc_lang.lock() {
            guard.0.clear();
            guard.0.push_str(video_id);
            guard.1.clear();
            guard.1.push_str(iso_lang);
        }
    }

    pub fn set_auto_sync_with_cc(&mut self, enabled: bool) -> Vec<WindowAction> {
        if enabled == self.cfg.auto_sync_with_cc {
            return Vec::new();
        }
        let mut actions = Vec::new();
        self.cfg.auto_sync_with_cc = enabled;
        if enabled {
            self.alignment.invalidate();
            self.track.last_auto_aligned_key.clear();
            save_config(&self.cfg);
            self.reconcile_lyrics_and_cc(false);
        } else {
            let (_, edit_actions) = self.apply_time_map_edit(
                TimeMapMutation::DisableAutoSync(AutoSyncSource::YoutubeCc),
                false,
            );
            actions.extend(edit_actions);
            save_config(&self.cfg);
        }
        actions.extend(self.refresh_audio_dsp_state());
        self.ensure_pacer();
        actions
    }

    /// Activates YouTube CC fallback when online lyrics are unavailable:
    /// 1) Buffered manual CC (matching expected language, or any language if user explicitly turned CC ON)
    /// 2) Full `self.track.ref_cc` cues (Manual or Auto-ASR) whenever user explicitly turned YouTube `[CC]` ON!
    pub(super) fn maybe_activate_user_cc_fallback(&mut self) -> bool {
        if self.track.has_online_lyrics
            || self.track.has_manual_override
            || self.source.ext_has_captions
            || self.source.showcase_active
            || self.source.last_ext_video_id.is_empty()
        {
            return false;
        }
        let vid = self.source.last_ext_video_id.clone();

        if let Some((fallback_cues, fallback_lang)) = self.track.pending_fallback_cc.take() {
            if self.source.ext_cc_user_enabled
                || cc_lang_matches_expected(
                    fallback_lang.as_deref(),
                    &self.track.resolved_iso_lang,
                )
            {
                return self.apply_youtube_captions(
                    &vid,
                    &fallback_cues,
                    fallback_lang.as_deref(),
                    false,
                );
            }
        }

        if self.source.ext_cc_user_enabled {
            if let Some((cues, lang, is_asr)) = self
                .track
                .ref_cc
                .as_ref()
                .filter(|r| r.video_id == vid && !r.cues.is_empty())
                .map(|r| (r.cues.clone(), r.lang.clone(), r.is_asr))
            {
                if self.apply_youtube_captions(&vid, &cues, lang.as_deref(), false) {
                    if is_asr {
                        self.track.source_badge = match lang.as_deref() {
                            Some(l) if !l.is_empty() => format!("YouTube CC (Auto · {l})"),
                            _ => "YouTube CC (Auto)".to_string(),
                        };
                    }
                    return true;
                }
            }
        }

        false
    }

    pub(super) fn apply_youtube_captions(
        &mut self,
        video_id: &str,
        cues: &[YoutubeCaptionCue],
        captions_lang: Option<&str>,
        cancel_online_lookup: bool,
    ) -> bool {
        if cues.is_empty() {
            return false;
        }
        let parsed = parse_youtube_captions_full(cues);
        if parsed.bubbles.is_empty() {
            return false;
        }
        if cancel_online_lookup {
            self.cancel_active_lookup();
        }
        self.flush_dsp_word_cache();
        self.reset_dsp_word_cache_state();
        self.reset_audio_dsp_session();
        self.track.is_live_wall_mode = false;
        self.source.ext_has_captions = true;
        self.set_active_caption_video(video_id);
        self.track.bubbles = parsed.bubbles;
        self.track.lines = parsed.lines;
        self.renderer.clear_word_cache();
        self.track.source_badge = match captions_lang {
            Some(lang) if !lang.is_empty() => format!("YouTube CC ({lang})"),
            _ => "YouTube CC".to_string(),
        };
        self.track.status_hint.clear();
        true
    }
}
