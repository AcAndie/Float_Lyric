//! Lyric lookup, candidate selection, identity updates and local lyric loading.

use super::*;

pub(super) fn provider_display_name(provider: &str) -> &'static str {
    let p = provider.strip_prefix("cache:").unwrap_or(provider);
    match p {
        "override" => "LRC Cục Bộ",
        "amll_ttml" => "AMLL TTML",
        "netease_yrc" => "NetEase YRC",
        "netease" => "NetEase",
        "qqmusic" => "QQ Music",
        "kugou_krc" => "Kugou KRC",
        "kugou" => "Kugou",
        "lrclib_exact" | "lrclib_cleaned" => "LRCLIB",
        "lrclib_plain" => "LRCLIB (Thuần)",
        _ => "Online",
    }
}

pub(super) fn format_display_badge(m: &MatchedLyrics, is_manual_override: bool, forced_cc: bool) -> String {
    let mut badge = match m.provider.as_str() {
        "override" => "LRC Cục Bộ".to_string(),
        "amll_ttml" => "AMLL TTML".to_string(),
        "netease_yrc" => "NetEase YRC".to_string(),
        "kugou_krc" => "Kugou KRC".to_string(),
        "qqmusic" => {
            if m.secondary_lrc.is_some() {
                "QQ Music (+Dịch)".to_string()
            } else {
                "QQ Music".to_string()
            }
        }
        "cache:amll_ttml" => "Cache (AMLL)".to_string(),
        "cache:netease_yrc" => "Cache (NetEase YRC)".to_string(),
        "cache:netease" => "Cache (NetEase)".to_string(),
        "cache:qqmusic" => "Cache (QQ Music)".to_string(),
        "cache:kugou_krc" => "Cache (Kugou KRC)".to_string(),
        "cache:kugou" => "Cache (Kugou)".to_string(),
        "cache:lrclib_plain" => {
            if forced_cc {
                "LRCLIB + YT CC".to_string()
            } else {
                "Cache (Ước lượng)".to_string()
            }
        }
        p if p.starts_with("cache") => "Cache (LRCLIB)".to_string(),
        "netease" => {
            if m.secondary_lrc.is_some() {
                "NetEase (+Dịch)".to_string()
            } else {
                "NetEase".to_string()
            }
        }
        "kugou" => "Kugou".to_string(),
        "lrclib_plain" => {
            if forced_cc {
                "LRCLIB + YT CC".to_string()
            } else {
                "LRCLIB (Ước lượng)".to_string()
            }
        }
        _ => "LRCLIB".to_string(),
    };
    if m.is_reference_fallback && !is_manual_override {
        badge.push_str(" · Lời gốc");
    }
    badge
}

pub(super) fn format_label(fmt: LyricFormat) -> &'static str {
    match fmt {
        LyricFormat::Ttml => "TTML",
        LyricFormat::Yrc => "YRC",
        LyricFormat::Krc => "KRC",
        LyricFormat::Lrc => "LRC",
        LyricFormat::Plain => "Thuần",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExtMetaUpgrade {
    None,
    /// Stale SPA title updated or YouTube Content ID arrived -> MUST replace even cached online lyrics!
    IdentityChanged,
    /// Delayed description / keywords arrived -> re-lookup (bypassing earlier NegativeHit) if still unresolved or title-only.
    RichMetaAdded,
}

/// Classifies whether a follow-up packet for the SAME `video_id` carries upgraded metadata
/// (e.g. SPA title caught up after navigation, or delayed Content ID / description / keywords arrived).
pub(super) fn classify_ext_meta_upgrade(
    prev_title: &str,
    prev_ctx: &TrackContext,
    pkt: &ExtensionMediaPacket,
    has_online_lyrics: bool,
    resolved_source: &str,
) -> ExtMetaUpgrade {
    if !pkt.title.trim().is_empty() && pkt.title.trim() != prev_title.trim() {
        return ExtMetaUpgrade::IdentityChanged;
    }
    if pkt.music_attribution.is_some() && prev_ctx.music_attribution != pkt.music_attribution {
        return ExtMetaUpgrade::IdentityChanged;
    }
    let got_new_desc = pkt.description.as_ref().is_some_and(|d| !d.trim().is_empty())
        && prev_ctx.description.is_none();
    let got_new_kws = !pkt.keywords.is_empty() && prev_ctx.keywords.is_empty();

    if got_new_desc || got_new_kws {
        let is_authoritative = matches!(resolved_source, "YouTube Music ID" | "Sửa tay");
        if !has_online_lyrics || !is_authoritative {
            return ExtMetaUpgrade::RichMetaAdded;
        }
    }
    ExtMetaUpgrade::None
}

pub(crate) fn is_effective_plain(
    cand_is_plain: bool,
    plain_upgraded_by_cc: bool,
    auto_sync_source: AutoSyncSource,
) -> bool {
    cand_is_plain && !plain_upgraded_by_cc && auto_sync_source != AutoSyncSource::YoutubeCc
}

impl AppState {
    pub(super) fn cancel_active_lookup(&mut self) {
        self.track.cancel_active_lookup();
    }

    /// Shared track-identity & lyric-candidate reset called across every track transition
    /// (stop, SMTC change, video change, SPA identity upgrade, showcase enter, manual drop)
    /// so no stale metadata, candidate pool, or lookup state leaks across tracks.
    pub(super) fn reset_track_lyric_state(&mut self, clear_ref_cc: bool) {
        self.flush_dsp_word_cache();
        self.dsp.reset_word_cache_state();
        self.alignment.invalidate();
        self.track.reset_lyric_state(clear_ref_cc);
        self.reset_audio_dsp_session();
        self.renderer.clear_word_cache();
        self.set_preferred_cc_lang("", "");
    }

    pub(crate) fn active_candidate_is_plain(&self) -> bool {
        let cand_is_plain = self
            .track
            .candidate_pool
            .get(self.track.active_candidate_idx)
            .is_some_and(|c| c.is_plain);
        is_effective_plain(
            cand_is_plain,
            self.track.plain_upgraded_by_cc,
            self.track.current_time_map.effective_auto_sync_source(),
        )
    }

    pub(crate) fn active_candidate_can_learn_words(&self) -> bool {
        let Some(cand) = self
            .track
            .candidate_pool
            .get(self.track.active_candidate_idx)
        else {
            return false;
        };
        self.track.drift_warning.is_none()
            && self.track.cc_sources.is_empty()
            && !self.track.current_time_map.is_user_customized()
            && !self.source.ext_has_captions
            && cand.format == LyricFormat::Lrc
            && !cand.is_plain
            && cand.provider != "override"
            && !self.track.has_manual_override
            && !lrc_has_enhanced_word_tags(&cand.raw_lrc)
            && count_eligible_word_lines(&self.track.lines, &self.track.bubbles) > 0
    }

    pub(super) fn current_query_override_key(&self) -> String {
        if !self.source.last_ext_video_id.is_empty() {
            format!("vid:{}", self.source.last_ext_video_id)
        } else {
            self.track.sig.clone()
        }
    }

    pub fn trigger_async_lyrics_lookup(&mut self, ctx: TrackContext, bypass_cache: bool) {
        self.cancel_active_lookup();
        let token = self.track.lookup_token;
        let fetcher = self.fetcher.clone();
        let pcfg = self.cfg.provider_config();
        let tx = self.lyrics_tx.clone();
        self.track.status_hint = format!("Đang tìm lời: {}...", ctx.title);

        self.track.lookup_in_flight = true;
        let handle = self.rt.spawn(async move {
            let outcome = fetcher
                .match_track_with_context(ctx, bypass_cache, pcfg)
                .await;
            let _ = tx.send(LyricsReadyMsg {
                lookup_token: token,
                outcome,
            });
        });
        self.track.active_lookup_handle = Some(handle);
    }

    pub(super) fn not_found_status_hint(&self) -> String {
        if self.track.cc_fetch_state == "none" {
            "Chưa tìm thấy lời (video không có CC) · Sửa tên bài hoặc kéo thả .lrc".to_string()
        } else {
            "Chưa tìm thấy lời · Bật nút CC trên YouTube để hiện phụ đề, sửa tên bài hoặc kéo thả .lrc"
                .to_string()
        }
    }

    pub fn apply_dropped_lrc_file(&mut self, path_str: &str) {
        let lower = path_str.to_lowercase();
        if !lower.ends_with(".lrc")
            && !lower.ends_with(".txt")
            && !lower.ends_with(".ttml")
            && !lower.ends_with(".yrc")
            && !lower.ends_with(".krc")
        {
            self.show_toast("Hỗ trợ kéo thả tệp .lrc, .ttml, .yrc, .krc hoặc .txt");
            return;
        }
        // Read via File::open + Read::take(MAX+1) to eliminate metadata/read TOCTOU races
        const MAX_DROP_BYTES: u64 = 2 * 1024 * 1024;
        let Ok(file) = fs::File::open(path_str) else {
            self.show_toast("Không đọc được tệp lời nhạc");
            return;
        };
        let mut raw_bytes = Vec::new();
        if std::io::Read::read_to_end(
            &mut std::io::Read::take(file, MAX_DROP_BYTES + 1),
            &mut raw_bytes,
        )
        .is_err()
        {
            self.show_toast("Không đọc được tệp lời nhạc");
            return;
        }
        if raw_bytes.len() as u64 > MAX_DROP_BYTES {
            self.show_toast("Tệp lời nhạc quá lớn (tối đa 2 MB)");
            return;
        }

        let decoded_str = if raw_bytes.starts_with(b"krc1") {
            match decrypt_kugou_krc_bytes(&raw_bytes) {
                Some(s) => s,
                None => {
                    self.show_toast("Không giải mã được tệp .krc");
                    return;
                }
            }
        } else {
            match String::from_utf8(raw_bytes) {
                Ok(s) => s,
                Err(_) => {
                    self.show_toast("Tệp lời nhạc phải dùng mã hóa UTF-8");
                    return;
                }
            }
        };

        let cleaned = decoded_str.trim_start_matches('\u{feff}').trim();
        if cleaned.is_empty() {
            return;
        }

        let fmt = detect_lyric_format(cleaned);
        let dur = if self.clock.duration > 5.0 {
            self.clock.duration
        } else {
            180.0
        };
        let parsed = parse_any_lyrics(cleaned, fmt, None, dur);
        if parsed.bubbles.is_empty() {
            self.show_toast("Tệp không có dòng lời hợp lệ");
            return;
        }

        let saved_permanently = !self.track.sig.is_empty()
            && !self.source.showcase_active
            && self.track.sig != "showcase";
        if saved_permanently {
            save_manual_override_for(
                &self.source.last_ext_video_id,
                &self.track.sig,
                self.clock.duration,
                cleaned,
            );
        }
        self.cancel_active_lookup();
        self.source.showcase_active = false;
        self.source.showcase_prev_video_id.clear();
        self.source.showcase_prev_sig.clear();
        self.reset_track_lyric_state(false);
        self.track.is_live_wall_mode = false;
        self.source.ext_has_captions = false;
        self.track.resolved_source = "Tệp .lrc cục bộ".to_string();
        self.track.has_manual_override = saved_permanently;
        self.track.current_time_map = LyricTimeMap::default();
        self.track.current_offset_ms = 0;
        self.persist_current_time_map();
        if self.source.playback_stopped {
            self.source.playback_stopped = false;
            self.ui.paused_fade_alpha = 1.0;
            self.ui.paused_since = Some(Instant::now());
        }
        if !self.source.last_ext_video_id.is_empty() {
            self.set_active_caption_video(&self.source.last_ext_video_id);
        }
        self.track.bubbles = parsed.bubbles;
        self.track.lines = parsed.lines;
        self.renderer.clear_word_cache();
        self.track.source_badge = match fmt {
            LyricFormat::Ttml => "TTML Cục Bộ".to_string(),
            LyricFormat::Yrc => "YRC Cục Bộ".to_string(),
            LyricFormat::Krc => "KRC Cục Bộ".to_string(),
            LyricFormat::Lrc => "LRC Cục Bộ".to_string(),
            LyricFormat::Plain => "Lời Cục Bộ (Ước lượng)".to_string(),
        };
        self.track.status_hint.clear();
        self.show_toast(if saved_permanently {
            "Đã gán & lưu tệp lời cho bài này!"
        } else {
            "Đã nạp tạm tệp lời (chưa có bài đang phát để lưu vĩnh viễn)"
        });
    }

    pub(super) fn apply_online_candidate(&mut self, idx: usize, forced_cc_aligned: bool) -> bool {
        let Some(m) = self.track.candidate_pool.get(idx).cloned() else {
            return false;
        };
        let fmt = if m.is_plain {
            LyricFormat::Plain
        } else {
            m.format
        };
        let dur_hint = if self.clock.duration > 5.0 {
            self.clock.duration
        } else {
            m.duration
        };
        let synced = parse_any_lyrics(&m.raw_lrc, fmt, m.secondary_lrc.as_deref(), dur_hint);
        if synced.bubbles.is_empty() {
            return false;
        }
        self.flush_dsp_word_cache();
        self.reset_dsp_word_cache_state();
        self.track.drift_warning = None;
        self.track.cc_sources.clear();
        self.track.plain_upgraded_by_cc = forced_cc_aligned;
        self.track.active_candidate_idx = idx;
        self.track.pending_fallback_cc = None;
        self.source.ext_has_captions = false;
        self.track.is_live_wall_mode = false;
        self.track.has_online_lyrics = true;
        self.track.has_manual_override = m.provider == "override";
        self.track.is_reference_fallback = m.is_reference_fallback;
        self.track.reference_orig_duration = m.matched_duration;
        self.track.matched_title = m.matched_title.clone();
        self.track.matched_artist = m.matched_artist.clone();
        self.track.bubbles = synced.bubbles;
        self.track.lines = synced.lines;
        self.renderer.clear_word_cache();
        self.track.source_badge =
            format_display_badge(&m, self.track.has_manual_override, forced_cc_aligned);
        self.track.status_hint.clear();
        true
    }

    /// Queue caption work, retaining the current presentation until a complete decision arrives.
    pub fn reconcile_lyrics_and_cc(&mut self, force_resync: bool) -> bool {
        if self.source.showcase_active
            || self.track.is_live_wall_mode
            || self.track.has_manual_override
            || !self.track.has_online_lyrics
            || self.track.candidate_pool.is_empty()
        {
            return false;
        }

        let matching_cc = self
            .track
            .ref_cc
            .as_ref()
            .filter(|cc| {
                !cc.video_id.is_empty()
                    && cc.video_id == self.source.last_ext_video_id
                    && cc_lang_matches_expected(cc.lang.as_deref(), &self.track.resolved_iso_lang)
            })
            .cloned();

        let user_customized = self.track.current_time_map.is_user_customized();
        if user_customized { return false; }
        if force_resync || self.cfg.auto_sync_with_cc {
            if let Some(cc) = matching_cc {
                return self.enqueue_alignment(cc, force_resync);
            }
        }
        if force_resync { return false; }
        let had_identity = self.track.current_time_map.is_identity();
        let toast = apply_worker_none_fallbacks(
            &mut self.track,
            self.clock.duration,
            &self.source.last_ext_video_id,
            self.cfg.auto_sync_with_cc,
            false,
        );
        self.track.last_auto_aligned_key.clear();
        if had_identity && !self.track.current_time_map.is_identity() {
            self.persist_current_time_map();
        }
        if let Some(msg) = toast {
            self.show_toast(msg);
        }
        self.ensure_pacer();
        false
    }

    pub fn select_candidate_by_index(&mut self, idx: usize) {
        if idx >= self.track.candidate_pool.len() || self.source.showcase_active {
            return;
        }
        self.track.user_picked_candidate = true;
        if self.apply_online_candidate(idx, false) {
            self.track.plain_upgraded_by_cc = false;
            self.reset_audio_dsp_session();
            if !self.track.current_time_map.is_user_customized() {
                self.track.current_time_map = LyricTimeMap::default();
                self.track.current_offset_ms = 0;
            }
            self.track.last_auto_aligned_key.clear();
            self.track.pending_provider_sync_hint = None;
            if !self.reconcile_lyrics_and_cc(false) {
                self.apply_dsp_word_cache_if_eligible();
            }
            let prov = provider_display_name(&self.track.candidate_pool[idx].provider);
            self.show_toast(format!("Đã chuyển sang bản lời: {prov}"));
            self.ensure_pacer();
        }
    }
}
