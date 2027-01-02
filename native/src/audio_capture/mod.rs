//! Windows WASAPI Process-Tree Loopback capture engine (`fl-audio` thread).
//!
//! Strict process isolation: ONLY `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE`
//! (Windows 10 Build >= 19041 / Windows 11) is used — NEVER falls back to global system loopback.

use crate::clock::{LyricTimeMap, TimeAnchor};
use crate::dsp_sync::{
    DspLockUpdate, LearnedLineUpdate, LiveDspAligner, PauseGateEvent, PlainVocalPacer,
    SyllableWordLearner, VocalFrame, VocalFrontEnd, VocalMaskTemplate, VocalPauseGate,
    DSP_WORD_CACHE_MIN_AUDIBLE_SEC,
};
use crate::logger;
use crate::lrc::SyncedLine;
use crate::prosody::{store_prosody, ProsodyTracker};
use crate::smtc::friendly_app_label;
use crate::window::WakeSender;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicU64;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{implement, Interface, PCWSTR, PROPVARIANT, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Media::Audio::{
    eConsole, eRender, ActivateAudioInterfaceAsync, AudioSessionStateActive,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX,
};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IAgileObject, IAgileObject_Impl, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::{
    CreateEventW, OpenProcess, QueryFullProcessImageNameW, SetEvent, WaitForMultipleObjects,
    WaitForSingleObject, INFINITE, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE,
};
use windows::Win32::System::Variant::VT_BLOB;

mod target;
use target::{is_process_loopback_supported_os, resolve_target_process_pid};
#[cfg(test)]
pub(crate) use target::{
    AudioSessionCandidate, build_supports_process_loopback, select_target_session_pid,
};

mod wasapi;
use wasapi::{
    ComMtaGuard, OwnedHandle, ActiveCapture, open_process_loopback_capture,
    drain_capture_packets,
};
#[cfg(test)]
use wasapi::open_process_sync_handle;
#[cfg(test)]
pub(crate) use wasapi::PinnedLoopbackActivation;

mod runtime;
use runtime::ActiveDspRuntime;
#[cfg(test)]
#[cfg(test)]
pub(crate) use runtime::scaled_hop_dt_sec;

mod worker;
pub use worker::AudioCaptureController;
#[cfg(test)]
pub(crate) use worker::should_zero_stale_energy;

const CAPTURE_SAMPLE_RATE: u32 = 48_000;
const CAPTURE_CHANNELS: u16 = 2;
const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const RETRY_STANDBY_MS: u32 = 5_000;
const ACTIVATE_TIMEOUT_MS: u64 = 1_500;
const MIN_PROCESS_LOOPBACK_BUILD: u32 = 19_041;
const DSP_AUDIBLE_PROGRESS_INTERVAL_SEC: f64 = 2.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioCaptureState {
    Idle,
    Listening { app_label: String },
    StandbyNoTarget,
    StandbyUnsupportedOs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DspSessionMode {
    LiveAlignOnly,
    LiveAlignAndLearn,
    PlainPace,
    WordLearnOnly,
    ProsodyOnly { is_speech: bool },
}

#[derive(Debug, Clone)]
pub enum DspSyncEvent {
    DriftWarning { track_gen: u64, delta: f64 },
    StateChanged {
        track_gen: u64,
        state: AudioCaptureState,
    },
    LockUpdated {
        track_gen: u64,
        update: DspLockUpdate,
    },
    PauseGate {
        track_gen: u64,
        event: PauseGateEvent,
    },
    PlainPos {
        track_gen: u64,
        lyric_sec: f64,
    },
    LineWordsLearned {
        track_gen: u64,
        seek_epoch: u64,
        update: LearnedLineUpdate,
        audible_sec: f64,
    },
    AudibleProgress {
        track_gen: u64,
        audible_sec: f64,
    },
}

#[derive(Debug, Clone)]
pub struct DspTrackSession {
    pub track_gen: u64,
    pub smtc_app_id: String,
    pub ext_driving: bool,
    pub mode: DspSessionMode,
    pub duration_sec: f64,
    pub initial_offset_sec: f64,
    pub lyric_rate: f64,
    pub anchors: Vec<TimeAnchor>,
    pub start_in_mid_mode: bool,
    pub media_anchor_sec: f64,
    pub playback_rate: f64,
    pub lines: Vec<SyncedLine>,
    pub words_per_line: Vec<Vec<String>>,
    pub monitor_spans: Vec<(f64, f64)>,
    pub learned_confidences: HashMap<usize, f32>,
}

#[cfg(test)]
mod tests;
