//! 100% pure-Rust, zero-AI Audio DSP Singing Voice Detection, Live Alignment & Pacing Engine.
//! Platform-independent (Win32-free) so every DSP component is deterministically unit-testable.

use crate::lrc::{LyricWordBubble, SyncedLine};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};

mod frontend;
pub use frontend::{VocalFrame, VocalFrontEnd};

mod template;
pub use template::VocalMaskTemplate;
use template::TEMPLATE_BIN_SEC;

mod aligner;
pub use aligner::{DspLockKind, DspLockUpdate, LiveDspAligner};
use aligner::SEEK_DISCONTINUITY_SEC;

mod pause_gate;
pub use pause_gate::{PauseGateEvent, VocalPauseGate};

mod plain_pacer;
pub use plain_pacer::PlainVocalPacer;

mod cache;
pub use cache::{
    DSP_WORD_CACHE_MIN_AUDIBLE_SEC, DSP_WORD_CACHE_UPGRADE_MARGIN, CachedLineWords,
    DspWordCacheEntry, dsp_word_cache_key, load_dsp_word_cache_in, save_dsp_word_cache_in,
    delete_dsp_word_cache_in,
};
#[cfg(test)]
pub use cache::{DSP_WORD_CACHE_VERSION, DSP_WORD_CACHE_TTL_SECS};

mod syllables;
pub use syllables::{estimate_word_syllables, normalized_chorus_key};

mod word_alignment;
use word_alignment::{
    LEARNER_MIN_WORDS, LEARNER_MAX_WORDS, LEARNER_PAD_SEC, LEARNER_ENTRY_GRACE_SEC,
    LEARNER_MIN_LINE_SPAN_SEC, LEARNER_MAX_ACTIVE_FRAMES, LEARNER_PRE_RING_LEN,
    LEARNER_MIN_MEAN_VOCAL_PROB, pick_onset_peaks, detect_vocal_active_end,
    internal_vocal_pauses, align_line_words_dp,
};
#[cfg(test)]
use word_alignment::{OnsetPeak, pause_warped_prior};

mod learner;
pub use learner::{LearnedLineUpdate, SyllableWordLearner, apply_learned_line_to_lyrics};

pub const DSP_FRAME_SIZE: usize = 2048;
pub const DSP_TARGET_HOP_HZ: f64 = 50.0;
pub const AUDIBLE_SILENCE_DBFS: f32 = -55.0;

#[cfg(test)]
mod tests;
