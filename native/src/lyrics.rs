use crate::config::{cache_dir, fnv1a_hex, overrides_dir};
use crate::lrc::has_lrc_timestamps;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchedLyrics {
    pub raw_lrc: String,
    pub duration: f64,
    /// "override" | "cache" | "lrclib_exact" | "lrclib_cleaned" | "lrclib_title" | "netease" | "kugou" | "lrclib_plain"
    pub provider: String,
    #[serde(default)]
    pub is_plain: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrclibItem {
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    artist_name: String,
    #[serde(default)]
    album_name: String,
    #[serde(default)]
    duration: f64,
    #[serde(default)]
    instrumental: bool,
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
}

const VERSION_TAGS: &[&str] = &[
    "remix",
    "live",
    "acoustic",
    "slowed",
    "sped up",
    "speed up",
    "nightcore",
    "karaoke",
    "instrumental",
    "cover",
    "lofi",
    "lo-fi",
    "8d",
    "piano version",
];

fn strip_vietnamese_diacritics(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let mapped = match ch {
            'à' | 'á' | 'ạ' | 'ả' | 'ã' | 'â' | 'ầ' | 'ấ' | 'ậ' | 'ẩ' | 'ẫ' | 'ă' | 'ằ' | 'ắ' | 'ặ' | 'ẳ' | 'ẵ'
            | 'À' | 'Á' | 'Ạ' | 'Ả' | 'Ã' | 'Â' | 'Ầ' | 'Ấ' | 'Ậ' | 'Ẩ' | 'Ẫ' | 'Ă' | 'Ằ' | 'Ắ' | 'Ặ' | 'Ẳ' | 'Ẵ' => 'a',
            'è' | 'é' | 'ẹ' | 'ẻ' | 'ẽ' | 'ê' | 'ề' | 'ế' | 'ệ' | 'ể' | 'ễ'
            | 'È' | 'É' | 'Ẹ' | 'Ẻ' | 'Ẽ' | 'Ê' | 'Ề' | 'Ế' | 'Ệ' | 'Ể' | 'Ễ' => 'e',
            'ì' | 'í' | 'ị' | 'ỉ' | 'ĩ' | 'Ì' | 'Í' | 'Ị' | 'Ỉ' | 'Ĩ' => 'i',
            'ò' | 'ó' | 'ọ' | 'ỏ' | 'õ' | 'ô' | 'ồ' | 'ố' | 'ộ' | 'ổ' | 'ỗ' | 'ơ' | 'ờ' | 'ớ' | 'ợ' | 'ở' | 'ỡ'
            | 'Ò' | 'Ó' | 'Ọ' | 'Ỏ' | 'Õ' | 'Ô' | 'Ồ' | 'Ố' | 'Ộ' | 'Ổ' | 'Ỗ' | 'Ơ' | 'Ờ' | 'Ớ' | 'Ợ' | 'Ở' | 'Ỡ' => 'o',
            'ù' | 'ú' | 'ụ' | 'ủ' | 'ũ' | 'ư' | 'ừ' | 'ứ' | 'ự' | 'ử' | 'ữ'
            | 'Ù' | 'Ú' | 'Ụ' | 'Ủ' | 'Ũ' | 'Ư' | 'Ừ' | 'Ứ' | 'Ự' | 'Ử' | 'Ữ' => 'u',
            'ỳ' | 'ý' | 'ỵ' | 'ỷ' | 'ỹ' | 'Ỳ' | 'Ý' | 'Ỵ' | 'Ỷ' | 'Ỹ' => 'y',
            'đ' | 'Đ' => 'd',
            other => other.to_ascii_lowercase(),
        };
        if mapped.is_alphanumeric() || mapped.is_whitespace() {
            out.push(mapped);
        } else {
            out.push(' ');
        }
    }
    out
}

fn tokenize(s: &str) -> HashSet<String> {
    strip_vietnamese_diacritics(s)
        .split_whitespace()
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

fn token_similarity(a: &str, b: &str) -> f64 {
    let sa = tokenize(a);
    let sb = tokenize(b);
    if sa.is_empty() || sb.is_empty() {
        return 0.0;
    }
    let overlap = sa.intersection(&sb).count() as f64;
    let union = sa.union(&sb).count() as f64;
    if union > 0.0 { overlap / union } else { 0.0 }
}

fn detect_version_tags(s: &str) -> HashSet<&'static str> {
    let lower = s.to_lowercase();
    VERSION_TAGS
        .iter()
        .copied()
        .filter(|tag| lower.contains(tag))
        .collect()
}

fn strip_bracketed_segments(s: &str, open: char, close: char) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for ch in s.chars() {
        if ch == open {
            depth += 1;
        } else if ch == close && depth > 0 {
            depth -= 1;
            out.push(' ');
        } else if depth == 0 {
            out.push(ch);
        }
    }
    out
}

fn clean_single_text(raw: &str) -> String {
    let mut s = strip_bracketed_segments(raw, '[', ']');
    s = strip_bracketed_segments(&s, '【', '】');
    s = strip_bracketed_segments(&s, '「', '」');
    s = strip_bracketed_segments(&s, '(', ')');

    for noise in [
        "official music video",
        "official video",
        "official audio",
        "official mv",
        "official visualizer",
        "official lyric video",
        "lyric video",
        "lyrics video",
        "full mv",
        "m/v",
        " mv",
        " lyrics",
        " lyric",
        " 4k",
        " hd",
        " hq",
    ] {
        loop {
            let lower = s.to_lowercase();
            if let Some(pos) = lower.find(noise) {
                s.replace_range(pos..pos + noise.len(), " ");
            } else {
                break;
            }
        }
    }

    for ft in [" feat.", " feat ", " ft.", " ft "] {
        let lower = s.to_lowercase();
        if let Some(pos) = lower.find(ft) {
            s.truncate(pos);
        }
    }

    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_artist_text(raw_artist: &str) -> String {
    let mut artist = raw_artist.trim().to_string();
    for suffix in [" - Topic", " - topic", "VEVO", " Official", " OFFICIAL", " Channel", " Music"] {
        if artist.ends_with(suffix) && artist.len() > suffix.len() + 1 {
            artist.truncate(artist.len() - suffix.len());
        }
    }
    for ft in [" feat.", " feat ", " ft.", " ft "] {
        let lower = artist.to_lowercase();
        if let Some(pos) = lower.find(ft) {
            artist.truncate(pos);
        }
    }
    let cleaned = artist.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = cleaned.to_lowercase();
    if matches!(lower.as_str(), "youtube" | "youtube music" | "soundcloud" | "unknown" | "chrome" | "edge" | "spotify") {
        String::new()
    } else {
        cleaned
    }
}

/// Generates ordered `(title, artist)` query hypotheses handling BOTH:
/// - Western format: `"Artist - Song Title"`
/// - Vietnamese / YouTube format: `"Tên Bài Hát - Ca Sĩ"` (using channel name similarity to pick best order first!)
/// - Pipe format: `"Tên Bài | Ca Sĩ"`
pub fn generate_query_hypotheses(raw_title: &str, raw_artist: &str) -> Vec<(String, String)> {
    let mut hyps: Vec<(String, String)> = Vec::new();
    let mut push_unique = |t: String, a: String| {
        let tt = t.trim().to_string();
        let aa = a.trim().to_string();
        if tt.is_empty() {
            return;
        }
        let key = format!("{}|{}", strip_vietnamese_diacritics(&tt), strip_vietnamese_diacritics(&aa));
        if !hyps.iter().any(|(et, ea)| {
            format!("{}|{}", strip_vietnamese_diacritics(et), strip_vietnamese_diacritics(ea)) == key
        }) {
            hyps.push((tt, aa));
        }
    };

    let clean_channel = clean_artist_text(raw_artist);

    // Split on pipe first (`|`, `｜`)
    let mut pipe_parts = raw_title.split(['|', '｜']);
    let main_part = pipe_parts.next().unwrap_or(raw_title);
    let pipe_tail = pipe_parts.next().map(clean_single_text).unwrap_or_default();

    let cleaned_main = clean_single_text(main_part);

    // Check for dash separator (` - `, ` – `, ` — `)
    let mut dash_pair: Option<(String, String)> = None;
    for sep in [" - ", " – ", " — "] {
        if let Some((l, r)) = cleaned_main.split_once(sep) {
            let left = clean_single_text(l);
            let right = clean_single_text(r);
            if !left.is_empty() && !right.is_empty() {
                dash_pair = Some((left, right));
                break;
            }
        }
    }

    if let Some((left, right)) = dash_pair {
        // Smart channel-matching heuristic:
        // e.g. Title="Nơi Này Có Anh - Sơn Tùng M-TP", Channel="Sơn Tùng M-TP Official" -> right matches channel -> Title=left, Artist=right!
        let sim_left = if clean_channel.is_empty() { 0.0 } else { token_similarity(&clean_channel, &left) };
        let sim_right = if clean_channel.is_empty() { 0.0 } else { token_similarity(&clean_channel, &right) };

        if sim_right > sim_left + 0.05 {
            // Vietnamese YouTube order: "Song Title - Artist"
            push_unique(left.clone(), right.clone());
            push_unique(right.clone(), left.clone());
        } else if sim_left > sim_right + 0.05 {
            // Western order: "Artist - Song Title"
            push_unique(right.clone(), left.clone());
            push_unique(left.clone(), right.clone());
        } else {
            // Ambiguous channel (e.g. reupload channel or Spotify): try BOTH directions!
            push_unique(left.clone(), right.clone());
            push_unique(right.clone(), left.clone());
        }
        push_unique(left, String::new());
        push_unique(right, String::new());
    } else {
        // No dash: primary title is cleaned_main
        if !clean_channel.is_empty() {
            push_unique(cleaned_main.clone(), clean_channel.clone());
        }
        // If pipe tail looks like an artist name (short, <= 4 words, not noise)
        if !pipe_tail.is_empty() && pipe_tail.split_whitespace().count() <= 4 {
            push_unique(cleaned_main.clone(), pipe_tail);
        }
        push_unique(cleaned_main, String::new());
    }

    drop(push_unique);

    if hyps.is_empty() {
        let fallback = raw_title.trim().to_string();
        if !fallback.is_empty() {
            hyps.push((fallback, clean_channel));
        }
    }

    hyps
}

pub fn track_signature(title: &str, artist: &str) -> String {
    let hyps = generate_query_hypotheses(title, artist);
    let (t, a) = hyps.first().cloned().unwrap_or_else(|| (title.to_string(), artist.to_string()));
    format!(
        "{}|{}",
        strip_vietnamese_diacritics(&a).split_whitespace().collect::<Vec<_>>().join(" "),
        strip_vietnamese_diacritics(&t).split_whitespace().collect::<Vec<_>>().join(" ")
    )
}

fn score_lrclib_item(
    it: &LrclibItem,
    hyps: &[(String, String)],
    query_tags: &HashSet<&'static str>,
    target_duration: Option<f64>,
    require_synced: bool,
) -> Option<f64> {
    if it.instrumental {
        return None;
    }
    let has_synced = it.synced_lyrics.as_deref().is_some_and(|s| !s.trim().is_empty());
    let has_plain = it.plain_lyrics.as_deref().is_some_and(|s| !s.trim().is_empty());
    if require_synced && !has_synced {
        return None;
    }
    if !has_synced && !has_plain {
        return None;
    }

    // Score against the BEST-matching hypothesis (handles both "Title - Artist" and "Artist - Title"!)
    let mut best_text_score = 0.0f64;
    let mut best_title_sim = 0.0f64;
    for (ht, ha) in hyps {
        let t_sim = token_similarity(ht, &it.track_name);
        let a_sim = if ha.is_empty() {
            0.35
        } else {
            token_similarity(ha, &it.artist_name)
        };
        let combined = t_sim * 650.0 + a_sim * 360.0;
        if combined > best_text_score {
            best_text_score = combined;
            best_title_sim = t_sim;
        }
    }

    // Reject completely unrelated songs
    if best_title_sim < 0.38 {
        return None;
    }

    let mut score = if has_synced { 1000.0 } else { 0.0 } + best_text_score;

    if let Some(dur) = target_duration {
        if dur > 5.0 && it.duration > 5.0 {
            let delta = (it.duration - dur).abs();
            if delta <= 2.5 {
                score += 360.0;
            }
            score -= (delta * 8.0).min(240.0);
        }
    }

    let cand_tags = detect_version_tags(&format!("{} {}", it.track_name, it.album_name));
    for tag in cand_tags {
        if !query_tags.contains(tag) {
            score -= 550.0;
        }
    }

    Some(score)
}

// ================================================================
// Persistent Disk Cache & Manual .lrc Overrides
// ================================================================

pub fn load_manual_override(sig: &str) -> Option<MatchedLyrics> {
    let path = overrides_dir().join(format!("{}.lrc", fnv1a_hex(sig)));
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(MatchedLyrics {
        raw_lrc: trimmed.to_string(),
        duration: 180.0,
        provider: "override".to_string(),
        is_plain: !has_lrc_timestamps(trimmed),
    })
}

pub fn save_manual_override(sig: &str, raw_lrc: &str) {
    let path = overrides_dir().join(format!("{}.lrc", fnv1a_hex(sig)));
    let _ = fs::write(path, raw_lrc.trim_start_matches('\u{feff}'));
}

pub fn clear_manual_override(sig: &str) {
    let path = overrides_dir().join(format!("{}.lrc", fnv1a_hex(sig)));
    let _ = fs::remove_file(path);
}

pub fn clear_cached_entry(sig: &str) {
    let path = cache_dir().join(format!("{}.json", fnv1a_hex(sig)));
    let _ = fs::remove_file(path);
}

fn load_cached(sig: &str) -> Option<MatchedLyrics> {
    let path = cache_dir().join(format!("{}.json", fnv1a_hex(sig)));
    let raw = fs::read_to_string(path).ok()?;
    let mut item = serde_json::from_str::<MatchedLyrics>(&raw).ok()?;
    item.provider = "cache".to_string();
    Some(item)
}

fn save_cached(sig: &str, matched: &MatchedLyrics) {
    let path = cache_dir().join(format!("{}.json", fnv1a_hex(sig)));
    if let Ok(json) = serde_json::to_string(matched) {
        let _ = fs::write(path, json);
    }
}

pub struct LyricsFetcher {
    client: reqwest::Client,
}

impl LyricsFetcher {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent("FloatLyric/0.2.0 (https://github.com/AcAndie/Float_Lyric)")
            .timeout(Duration::from_secs(7))
            .build()
            .expect("Failed to create HTTP client");
        Self { client }
    }

    /// 6-Tier Multi-Provider Matcher:
    /// 0. User dropped/saved manual .lrc override
    /// 1. Local disk cache (unless bypass_cache = true)
    /// 2. LRCLIB Exact (/api/get)
    /// 3. LRCLIB Smart Multi-Hypothesis Search (2-way VN/Western Title-Artist + Title-Only)
    /// 4. NetEase Cloud Music (V-Pop / Asian)
    /// 5. Kugou Music (V-Pop / C-Pop / J-Pop / K-Pop synced LRC)
    /// 6. LRCLIB Plain Lyrics fallback (estimated pacing when no synced lyrics exist anywhere)
    pub async fn match_track(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration: f64,
        bypass_cache: bool,
    ) -> Option<MatchedLyrics> {
        let sig = track_signature(title, artist);

        // Tier 0: Permanent user .lrc override
        if let Some(ov) = load_manual_override(&sig) {
            return Some(ov);
        }

        // Tier 1: Local disk cache
        if !bypass_cache {
            if let Some(cached) = load_cached(&sig) {
                return Some(cached);
            }
        }

        let target_dur = if duration > 5.0 { Some(duration) } else { None };
        let hyps = generate_query_hypotheses(title, artist);
        let query_tags = detect_version_tags(&format!("{title} {artist}"));

        // Tier 2: LRCLIB Exact /api/get for top hypothesis with artist
        if let Some((top_t, top_a)) = hyps.iter().find(|(_, a)| !a.is_empty()) {
            let mut params = vec![
                ("track_name", top_t.clone()),
                ("artist_name", top_a.clone()),
            ];
            if !album.trim().is_empty() {
                params.push(("album_name", album.trim().to_string()));
            }
            if let Some(d) = target_dur {
                params.push(("duration", (d.round() as i64).to_string()));
            }
            if let Ok(res) = self.client.get("https://lrclib.net/api/get").query(&params).send().await {
                if res.status().is_success() {
                    if let Ok(item) = res.json::<LrclibItem>().await {
                        if !item.instrumental {
                            if let Some(lrc) = item.synced_lyrics.filter(|s| !s.trim().is_empty()) {
                                let matched = MatchedLyrics {
                                    raw_lrc: lrc,
                                    duration: if item.duration > 5.0 { item.duration } else { duration },
                                    provider: "lrclib_exact".to_string(),
                                    is_plain: false,
                                };
                                save_cached(&sig, &matched);
                                return Some(matched);
                            }
                        }
                    }
                }
            }
        }

        // Tier 3: LRCLIB Multi-Hypothesis Search (tries BOTH "Title - Artist" and "Artist - Title" + Title-only!)
        let mut all_lrclib_candidates: Vec<LrclibItem> = Vec::new();
        for (ht, ha) in hyps.iter().take(4) {
            let req = if !ha.is_empty() {
                self.client
                    .get("https://lrclib.net/api/search")
                    .query(&[("track_name", ht.as_str()), ("artist_name", ha.as_str())])
            } else {
                self.client
                    .get("https://lrclib.net/api/search")
                    .query(&[("q", ht.as_str())])
            };

            if let Ok(res) = req.send().await {
                if res.status().is_success() {
                    if let Ok(items) = res.json::<Vec<LrclibItem>>().await {
                        all_lrclib_candidates.extend(items);
                    }
                }
            }

            // Early exit as soon as we find a high-confidence synced match!
            if let Some(best) = all_lrclib_candidates
                .iter()
                .filter_map(|it| score_lrclib_item(it, &hyps, &query_tags, target_dur, true).map(|sc| (it, sc)))
                .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            {
                if best.1 >= 1450.0 {
                    if let Some(ref lrc) = best.0.synced_lyrics {
                        let matched = MatchedLyrics {
                            raw_lrc: lrc.clone(),
                            duration: if best.0.duration > 5.0 { best.0.duration } else { duration },
                            provider: if ha.is_empty() { "lrclib_title" } else { "lrclib_cleaned" }.to_string(),
                            is_plain: false,
                        };
                        save_cached(&sig, &matched);
                        return Some(matched);
                    }
                }
            }
        }

        // Pick best synced LRCLIB match across all hypotheses if any qualified
        if let Some((best, _)) = all_lrclib_candidates
            .iter()
            .filter_map(|it| score_lrclib_item(it, &hyps, &query_tags, target_dur, true).map(|sc| (it, sc)))
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        {
            if let Some(ref lrc) = best.synced_lyrics {
                let matched = MatchedLyrics {
                    raw_lrc: lrc.clone(),
                    duration: if best.duration > 5.0 { best.duration } else { duration },
                    provider: "lrclib_cleaned".to_string(),
                    is_plain: false,
                };
                save_cached(&sig, &matched);
                return Some(matched);
            }
        }

        // Tier 4: NetEase Cloud Music fallback (tries top 2 hypotheses for V-Pop / Asian songs)
        for (ht, ha) in hyps.iter().take(2) {
            if let Some(ne) = self.search_netease(ht, ha, target_dur).await {
                save_cached(&sig, &ne);
                return Some(ne);
            }
        }

        // Tier 5: Kugou Music fallback (broad Asian / V-Pop / C-Pop / J-Pop synced LRC database)
        for (ht, ha) in hyps.iter().take(2) {
            if let Some(kg) = self.search_kugou(ht, ha, target_dur).await {
                save_cached(&sig, &kg);
                return Some(kg);
            }
        }

        // Tier 6: Last-resort LRCLIB plainLyrics fallback (estimated pacing instead of blank screen!)
        if let Some((best_plain, _)) = all_lrclib_candidates
            .iter()
            .filter_map(|it| score_lrclib_item(it, &hyps, &query_tags, target_dur, false).map(|sc| (it, sc)))
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        {
            if let Some(ref plain) = best_plain.plain_lyrics {
                if !plain.trim().is_empty() {
                    let matched = MatchedLyrics {
                        raw_lrc: plain.clone(),
                        duration: if best_plain.duration > 5.0 { best_plain.duration } else { duration },
                        provider: "lrclib_plain".to_string(),
                        is_plain: true,
                    };
                    save_cached(&sig, &matched);
                    return Some(matched);
                }
            }
        }

        None
    }

    async fn search_netease(
        &self,
        title: &str,
        artist: &str,
        target_dur: Option<f64>,
    ) -> Option<MatchedLyrics> {
        #[derive(Deserialize)]
        struct NeSearchResp {
            result: Option<NeSearchResult>,
        }
        #[derive(Deserialize)]
        struct NeSearchResult {
            songs: Option<Vec<NeSong>>,
        }
        #[derive(Deserialize)]
        struct NeSong {
            id: u64,
            name: String,
            #[serde(default)]
            duration: f64,
            #[serde(default)]
            artists: Vec<NeArtist>,
        }
        #[derive(Deserialize)]
        struct NeArtist {
            name: String,
        }
        #[derive(Deserialize)]
        struct NeLyricResp {
            lrc: Option<NeLrcObj>,
        }
        #[derive(Deserialize)]
        struct NeLrcObj {
            lyric: Option<String>,
        }

        let query = if artist.is_empty() {
            title.to_string()
        } else {
            format!("{title} {artist}")
        };

        let search_res = self
            .client
            .post("https://music.163.com/api/search/get/web")
            .header("Referer", "https://music.163.com/")
            .form(&[("s", query.as_str()), ("type", "1"), ("limit", "8"), ("offset", "0")])
            .send()
            .await
            .ok()?;

        if !search_res.status().is_success() {
            return None;
        }
        let parsed = search_res.json::<NeSearchResp>().await.ok()?;
        let songs = parsed.result?.songs?;

        let best_song = songs
            .into_iter()
            .filter(|s| token_similarity(title, &s.name) >= 0.42)
            .max_by(|a, b| {
                let sc = |s: &NeSong| -> f64 {
                    let a_names = s.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(" ");
                    let mut score = token_similarity(title, &s.name) * 600.0;
                    if !artist.is_empty() {
                        score += token_similarity(artist, &a_names) * 320.0;
                    }
                    if let Some(td) = target_dur {
                        let d_sec = s.duration / 1000.0;
                        if d_sec > 5.0 {
                            score -= ((d_sec - td).abs() * 10.0).min(240.0);
                        }
                    }
                    score
                };
                sc(a).partial_cmp(&sc(b)).unwrap_or(std::cmp::Ordering::Equal)
            })?;

        let lrc_url = format!(
            "https://music.163.com/api/song/lyric?id={}&lv=1&kv=1&tv=-1",
            best_song.id
        );
        let lrc_res = self
            .client
            .get(&lrc_url)
            .header("Referer", "https://music.163.com/")
            .send()
            .await
            .ok()?;

        if !lrc_res.status().is_success() {
            return None;
        }
        let lrc_json = lrc_res.json::<NeLyricResp>().await.ok()?;
        let raw_lrc = lrc_json.lrc?.lyric?;
        if !has_lrc_timestamps(&raw_lrc) {
            return None;
        }

        Some(MatchedLyrics {
            raw_lrc,
            duration: (best_song.duration / 1000.0).max(target_dur.unwrap_or(180.0)),
            provider: "netease".to_string(),
            is_plain: false,
        })
    }

    async fn search_kugou(
        &self,
        title: &str,
        artist: &str,
        target_dur: Option<f64>,
    ) -> Option<MatchedLyrics> {
        #[derive(Deserialize)]
        struct KgSearchResp {
            #[serde(default)]
            candidates: Vec<KgCandidate>,
        }
        #[derive(Deserialize)]
        struct KgCandidate {
            id: String,
            accesskey: String,
            #[serde(default)]
            song: String,
            #[serde(default)]
            singer: String,
            #[serde(default)]
            duration: f64, // milliseconds
        }
        #[derive(Deserialize)]
        struct KgDownloadResp {
            content: Option<String>,
        }

        let keyword = if artist.is_empty() {
            title.to_string()
        } else {
            format!("{artist} - {title}")
        };
        let dur_ms = (target_dur.unwrap_or(180.0) * 1000.0).round() as i64;

        let search_res = self
            .client
            .get("http://lyrics.kugou.com/search")
            .query(&[
                ("ver", "1"),
                ("man", "yes"),
                ("client", "pc"),
                ("keyword", keyword.as_str()),
                ("duration", &dur_ms.to_string()),
            ])
            .send()
            .await
            .ok()?;

        if !search_res.status().is_success() {
            return None;
        }
        let parsed = search_res.json::<KgSearchResp>().await.ok()?;
        let best = parsed
            .candidates
            .into_iter()
            .filter(|c| !c.id.is_empty() && !c.accesskey.is_empty() && token_similarity(title, &c.song) >= 0.42)
            .max_by(|a, b| {
                let sc = |c: &KgCandidate| -> f64 {
                    let mut score = token_similarity(title, &c.song) * 600.0;
                    if !artist.is_empty() {
                        score += token_similarity(artist, &c.singer) * 320.0;
                    }
                    if let Some(td) = target_dur {
                        let d_sec = c.duration / 1000.0;
                        if d_sec > 5.0 {
                            score -= ((d_sec - td).abs() * 10.0).min(240.0);
                        }
                    }
                    score
                };
                sc(a).partial_cmp(&sc(b)).unwrap_or(std::cmp::Ordering::Equal)
            })?;

        let dl_res = self
            .client
            .get("http://lyrics.kugou.com/download")
            .query(&[
                ("ver", "1"),
                ("client", "pc"),
                ("id", best.id.as_str()),
                ("accesskey", best.accesskey.as_str()),
                ("fmt", "lrc"),
                ("charset", "utf8"),
            ])
            .send()
            .await
            .ok()?;

        if !dl_res.status().is_success() {
            return None;
        }
        let dl_json = dl_res.json::<KgDownloadResp>().await.ok()?;
        let b64 = dl_json.content?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
        let raw_lrc = String::from_utf8(bytes).ok()?.trim_start_matches('\u{feff}').to_string();
        if !has_lrc_timestamps(&raw_lrc) {
            return None;
        }

        Some(MatchedLyrics {
            raw_lrc,
            duration: (best.duration / 1000.0).max(target_dur.unwrap_or(180.0)),
            provider: "kugou".to_string(),
            is_plain: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vietnamese_title_artist_reversed_order() {
        // Common V-Pop YouTube MV format: "Song Title - Artist" with channel = Artist Official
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

        // Pipe format without dash: "LẦN CUỐI | Ngọt"
        let pipe_hyps = generate_query_hypotheses("LẦN CUỐI (đi bên em xót xa) | Ngọt", "Ngọt");
        assert_eq!(pipe_hyps[0].0, "LẦN CUỐI");
        assert_eq!(pipe_hyps[0].1, "Ngọt");
    }
}
