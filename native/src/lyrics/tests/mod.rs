use super::*;
use crate::providers::metadata::{
    detect_script_lang, extract_description_credits, extract_keyword_clues,
    lyric_language_penalty, MusicAttribution,
};
use crate::providers::{
    choose_secondary_lrc, clean_artist_text, clean_single_text, detect_version_tags,
    generate_query_hypotheses, generate_search_plan, is_likely_reup_channel,
    token_similarity, version_tag_penalty,
};

mod cache_and_overrides;
mod queries_and_scoring;
