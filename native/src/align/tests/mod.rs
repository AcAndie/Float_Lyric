use super::*;
use crate::lrc::{parse_lrc_full, LyricFormat, YoutubeCaptionSeg};

fn make_cue(start_sec: f64, dur_sec: f64, text: &str) -> YoutubeCaptionCue {
    YoutubeCaptionCue {
        start_ms: start_sec * 1000.0,
        duration_ms: dur_sec * 1000.0,
        text: text.to_string(),
        segs: Vec::new(),
    }
}

mod piecewise_and_consensus;
mod verified_and_hybrid;

mod stabilization_2_4;
