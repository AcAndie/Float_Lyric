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

enum CaptureCmd {
    StartSession(Box<DspTrackSession>),
    SyncClock {
        track_gen: u64,
        seek_epoch: u64,
        media_t: f64,
        playback_rate: f64,
        is_seek: bool,
    },
    StopCapture,
    Resume,
    Shutdown,
}

pub(crate) struct AudioSessionCandidate {
    pub pid: u32,
    pub exe_name: String,
    pub aumid: Option<String>,
    pub is_active: bool,
}

pub(crate) fn build_supports_process_loopback(build_number: u32) -> bool {
    build_number >= MIN_PROCESS_LOOPBACK_BUILD
}

pub(crate) fn should_zero_stale_energy(elapsed_ms: u64) -> bool {
    elapsed_ms >= 200
}

pub(crate) fn scaled_hop_dt_sec(playback_rate: f64) -> f64 {
    let rate = if playback_rate.is_finite() && playback_rate > 0.05 {
        playback_rate.clamp(0.25, 4.0)
    } else {
        1.0
    };
    0.02 * rate
}

fn is_known_browser_smtc_id(smtc_app_id: &str) -> bool {
    let tok = normalize_app_token(smtc_app_id);
    if !tok.is_empty() && is_known_browser_exe(&format!("{tok}.exe")) {
        return true;
    }
    let friendly = friendly_app_label(smtc_app_id).to_ascii_lowercase();
    matches!(
        friendly.as_str(),
        "google chrome" | "microsoft edge" | "brave" | "opera" | "vivaldi" | "firefox"
    )
}

fn is_known_browser_exe(exe_lower: &str) -> bool {
    matches!(
        exe_lower,
        "chrome.exe"
            | "msedge.exe"
            | "brave.exe"
            | "opera.exe"
            | "vivaldi.exe"
            | "firefox.exe"
            | "arc.exe"
            | "waterfox.exe"
            | "zen.exe"
    )
}

fn is_chromium_browser_exe(exe_lower: &str) -> bool {
    matches!(
        exe_lower,
        "chrome.exe" | "msedge.exe" | "brave.exe" | "opera.exe" | "vivaldi.exe" | "arc.exe"
    )
}

fn normalize_app_token(s: &str) -> String {
    let tail = s.trim().rsplit(['\\', '/', '!']).next().unwrap_or(s.trim());
    let no_exe = tail
        .strip_suffix(".exe")
        .or_else(|| tail.strip_suffix(".EXE"))
        .unwrap_or(tail);
    no_exe.to_ascii_lowercase()
}

fn session_matches_smtc_app(cand: &AudioSessionCandidate, smtc_app_id: &str) -> bool {
    let target = smtc_app_id.trim();
    if target.is_empty() {
        return false;
    }
    let target_lower = target.to_ascii_lowercase();
    let exe_lower = cand.exe_name.to_ascii_lowercase();

    // 1. Exact AUMID or exe match
    if let Some(ref aumid) = cand.aumid {
        let a_low = aumid.to_ascii_lowercase();
        if a_low == target_lower || target_lower.contains(&a_low) || a_low.contains(&target_lower) {
            return true;
        }
    }
    if !exe_lower.is_empty() && (exe_lower == target_lower || target_lower.ends_with(&exe_lower)) {
        return true;
    }

    // 2. Normalized stem or friendly label match (handles UWP package IDs like `SpotifyAB...` vs `Spotify.exe`)
    let target_tok = normalize_app_token(target);
    let exe_tok = normalize_app_token(&cand.exe_name);
    if !target_tok.is_empty() && !exe_tok.is_empty() && target_tok == exe_tok {
        return true;
    }
    let target_friendly = friendly_app_label(target).to_ascii_lowercase();
    let exe_friendly = friendly_app_label(&cand.exe_name).to_ascii_lowercase();
    !target_friendly.is_empty()
        && target_friendly != "không rõ"
        && target_friendly == exe_friendly
}

/// Strictly selects a target audio session PID matching SMTC or active browser (when Extension drives).
/// NEVER picks unrelated apps (Discord, games, etc.) and NEVER falls back to system loopback!
pub(crate) fn select_target_session_pid(
    sessions: &[AudioSessionCandidate],
    smtc_app_id: &str,
    ext_driving: bool,
) -> Option<(u32, String)> {
    let target = smtc_app_id.trim();

    if ext_driving {
        // Extension drives browser playback: prefer `smtc_app_id` ONLY if it names a known browser
        // (never capture a stale paused/background Spotify session while YouTube is playing!).
        if !target.is_empty() && is_known_browser_smtc_id(target) {
            if let Some(c) = sessions
                .iter()
                .find(|c| c.pid != 0 && c.is_active && session_matches_smtc_app(c, target))
            {
                return Some((c.pid, c.exe_name.clone()));
            }
        }
        // Otherwise match ONLY an active known browser session
        if let Some(c) = sessions.iter().find(|c| {
            c.pid != 0 && c.is_active && is_known_browser_exe(&c.exe_name.to_ascii_lowercase())
        }) {
            return Some((c.pid, c.exe_name.clone()));
        }
        return None;
    }

    if !target.is_empty() {
        // Prefer Active exact match first
        if let Some(c) = sessions
            .iter()
            .find(|c| c.pid != 0 && c.is_active && session_matches_smtc_app(c, target))
        {
            return Some((c.pid, c.exe_name.clone()));
        }
        // Fallback to Inactive ONLY on exact SMTC match (e.g. player just resumed)
        if let Some(c) = sessions
            .iter()
            .find(|c| c.pid != 0 && session_matches_smtc_app(c, target))
        {
            return Some((c.pid, c.exe_name.clone()));
        }
    }

    None
}

// ================================================================
// Win32 / WASAPI Process-Tree Loopback Implementation
// ================================================================

struct ComMtaGuard(bool);
impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

struct OwnedHandle(HANDLE);
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    fn create_event(manual_reset: bool) -> Option<Self> {
        let h = unsafe { CreateEventW(None, manual_reset, false, PCWSTR::null()) }.ok()?;
        Some(Self(h))
    }

    fn signal(&self) {
        unsafe {
            let _ = SetEvent(self.0);
        }
    }

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct SharedControl {
    queue: Mutex<VecDeque<CaptureCmd>>,
    wake: OwnedHandle,
}

impl SharedControl {
    fn push(&self, cmd: CaptureCmd) {
        if let Ok(mut q) = self.queue.lock() {
            q.push_back(cmd);
        }
        self.wake.signal();
    }

    fn drain(&self, out: &mut Vec<CaptureCmd>) {
        if let Ok(mut q) = self.queue.lock() {
            out.extend(q.drain(..));
        }
    }
}

pub struct AudioCaptureController {
    ctrl: Arc<SharedControl>,
    prosody_slot: Arc<AtomicU64>,
}

impl AudioCaptureController {
    pub fn spawn(event_tx: WakeSender<DspSyncEvent>) -> (Self, Arc<AtomicU64>) {
        let prosody_slot = Arc::new(AtomicU64::new(0));
        let wake = OwnedHandle::create_event(false).expect("Failed to create audio control event");
        let ctrl = Arc::new(SharedControl {
            queue: Mutex::new(VecDeque::new()),
            wake,
        });

        let bg_ctrl = ctrl.clone();
        let bg_prosody = prosody_slot.clone();
        let _ = std::thread::Builder::new()
            .name("fl-audio".to_string())
            .stack_size(512 * 1024)
            .spawn(move || {
                audio_worker_main(bg_ctrl, bg_prosody, event_tx);
            });

        (
            Self {
                ctrl,
                prosody_slot: prosody_slot.clone(),
            },
            prosody_slot,
        )
    }

    pub fn start_session(&self, session: DspTrackSession) {
        self.ctrl.push(CaptureCmd::StartSession(Box::new(session)));
    }

    pub fn sync_clock(&self, track_gen: u64, seek_epoch: u64, media_t: f64, playback_rate: f64, is_seek: bool) {
        self.ctrl.push(CaptureCmd::SyncClock {
            track_gen,
            seek_epoch,
            media_t,
            playback_rate,
            is_seek,
        });
    }

    pub fn stop_capture(&self) {
        store_prosody(&self.prosody_slot, Default::default());
        self.ctrl.push(CaptureCmd::StopCapture);
    }

    pub fn notify_resume(&self) {
        self.ctrl.push(CaptureCmd::Resume);
    }

    pub fn shutdown(&self) {
        store_prosody(&self.prosody_slot, Default::default());
        self.ctrl.push(CaptureCmd::Shutdown);
    }
}

#[repr(C)]
struct RawBlob {
    cb_size: u32,
    p_blob_data: *mut u8,
}

/// Exact Windows ABI `PROPVARIANT` layout for `VT_BLOB` without a `Drop` impl,
/// guaranteeing `PropVariantClear` is NEVER called on stack-owned `AUDIOCLIENT_ACTIVATION_PARAMS`.
#[repr(C)]
struct RawBlobPropVariant {
    vt: u16,
    reserved1: u16,
    reserved2: u16,
    reserved3: u16,
    blob: RawBlob,
}

const _: () = assert!(
    std::mem::size_of::<RawBlobPropVariant>() == std::mem::size_of::<PROPVARIANT>()
);

/// Heap-pinned activation parameter bundle held by `ActivationHandler` (via COM refcount) so
/// `ActivateAudioInterfaceAsync` never touches freed stack memory even if waiting times out!
pub(crate) struct PinnedLoopbackActivation {
    // Field order matters: `raw_pv` drops before `params` (and `RawBlobPropVariant` has no Drop).
    raw_pv: Box<RawBlobPropVariant>,
    // Retained in non-test builds so `raw_pv.blob.p_blob_data` stays valid until `ActivationHandler` drops.
    #[allow(dead_code)]
    params: Box<AUDIOCLIENT_ACTIVATION_PARAMS>,
}

// Safe because after construction both heap boxes are read-only and stay alive together until
// Windows releases the `ActivationHandler` COM object.
unsafe impl Send for PinnedLoopbackActivation {}
unsafe impl Sync for PinnedLoopbackActivation {}

impl PinnedLoopbackActivation {
    pub(crate) fn new(pid: u32) -> Self {
        let mut params = Box::new(AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        });
        let p_blob_data = (&mut *params as *mut AUDIOCLIENT_ACTIVATION_PARAMS).cast::<u8>();
        let raw_pv = Box::new(RawBlobPropVariant {
            vt: VT_BLOB.0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
            blob: RawBlob {
                cb_size: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                p_blob_data,
            },
        });
        Self { raw_pv, params }
    }

    pub(crate) fn propvariant_ptr(&self) -> *const PROPVARIANT {
        (&*self.raw_pv as *const RawBlobPropVariant).cast::<PROPVARIANT>()
    }

    #[cfg(test)]
    pub(crate) fn params_ptr(&self) -> *const AUDIOCLIENT_ACTIVATION_PARAMS {
        &*self.params as *const AUDIOCLIENT_ACTIVATION_PARAMS
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct ActivationHandler {
    tx: Mutex<Option<mpsc::SyncSender<()>>>,
    _pinned_params: Arc<PinnedLoopbackActivation>,
}

impl IAgileObject_Impl for ActivationHandler_Impl {}

fn open_process_sync_handle(pid: u32) -> Option<OwnedHandle> {
    if pid == 0 {
        return None;
    }
    let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok()?;
    Some(OwnedHandle(h))
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
    fn ActivateCompleted(
        &self,
        _activateoperation: Option<&IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        if let Ok(mut guard) = self.tx.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.try_send(());
            }
        }
        Ok(())
    }
}

fn is_process_loopback_supported_os() -> bool {
    type RtlGetVersionFn = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;
    unsafe {
        let Ok(ntdll) = GetModuleHandleW(windows::core::w!("ntdll.dll")) else {
            return false;
        };
        let Some(proc) = GetProcAddress(ntdll, windows::core::s!("RtlGetVersion")) else {
            return false;
        };
        let rtl_get_version: RtlGetVersionFn = std::mem::transmute(proc);
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        if rtl_get_version(&mut info) == 0 {
            info.dwMajorVersion > 10
                || (info.dwMajorVersion == 10 && build_supports_process_loopback(info.dwBuildNumber))
        } else {
            false
        }
    }
}

fn query_process_exe_and_aumid(pid: u32) -> (String, Option<String>) {
    if pid == 0 {
        return (String::new(), None);
    }
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return (String::new(), None);
        };
        let _guard = OwnedHandle(handle);

        let mut path_buf = [0u16; 512];
        let mut path_len = path_buf.len() as u32;
        let exe_name = if QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path_buf.as_mut_ptr()),
            &mut path_len,
        )
        .is_ok()
        {
            let full = String::from_utf16_lossy(&path_buf[..path_len as usize]);
            full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string()
        } else {
            String::new()
        };

        let mut aumid_len: u32 = 256;
        let mut aumid_buf = [0u16; 256];
        let aumid = if GetApplicationUserModelId(
            handle,
            &mut aumid_len,
            PWSTR(aumid_buf.as_mut_ptr()),
        ) == ERROR_SUCCESS
            && aumid_len > 1
        {
            let trimmed_len = (aumid_len as usize).saturating_sub(1).min(aumid_buf.len());
            Some(String::from_utf16_lossy(&aumid_buf[..trimmed_len]))
        } else {
            None
        };

        (exe_name, aumid)
    }
}

/// For Chromium browsers whose audio renders inside a child utility process,
/// walk up the process tree to the topmost process sharing the same executable name
/// so `INCLUDE_TARGET_PROCESS_TREE` covers all tabs and audio service workers cleanly.
fn resolve_browser_root_pid(pid: u32, exe_name: &str) -> u32 {
    let target_lower = exe_name.to_ascii_lowercase();
    if !is_chromium_browser_exe(&target_lower) {
        return pid;
    }
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return pid;
        };
        let _guard = OwnedHandle(snap);

        let mut parent_map: HashMap<u32, (u32, String)> = HashMap::new();
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let nul = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..nul]).to_ascii_lowercase();
                parent_map.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }

        let mut cur = pid;
        for _ in 0..8 {
            let Some(&(parent_pid, _)) = parent_map.get(&cur) else {
                break;
            };
            if parent_pid == 0 || parent_pid == cur {
                break;
            }
            if let Some((_, parent_name)) = parent_map.get(&parent_pid) {
                if parent_name == &target_lower {
                    cur = parent_pid;
                    continue;
                }
            }
            break;
        }
        cur
    }
}

fn resolve_target_process_pid(smtc_app_id: &str, ext_driving: bool) -> Option<(u32, String)> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let mgr: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).ok()?;
        let sess_enum = mgr.GetSessionEnumerator().ok()?;
        let count = sess_enum.GetCount().ok()?;

        let mut candidates = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(ctrl) = sess_enum.GetSession(i) else {
                continue;
            };
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(pid) = ctrl2.GetProcessId() else {
                continue;
            };
            if pid == 0 {
                continue;
            }
            let is_active = ctrl.GetState().is_ok_and(|st| st == AudioSessionStateActive);
            let (exe_name, aumid) = query_process_exe_and_aumid(pid);
            if !exe_name.is_empty() || aumid.is_some() {
                candidates.push(AudioSessionCandidate {
                    pid,
                    exe_name,
                    aumid,
                    is_active,
                });
            }
        }

        let (matched_pid, exe_name) = select_target_session_pid(&candidates, smtc_app_id, ext_driving)?;
        let root_pid = resolve_browser_root_pid(matched_pid, &exe_name);
        let label = friendly_app_label(if !exe_name.is_empty() {
            &exe_name
        } else {
            smtc_app_id
        });
        Some((root_pid, label))
    }
}

struct ActiveCapture {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    cap_event: OwnedHandle,
    proc_handle: Option<OwnedHandle>,
    last_packet_at: Instant,
    pid: u32,
    app_label: String,
}

impl Drop for ActiveCapture {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

fn open_process_loopback_capture(pid: u32, app_label: String) -> Result<ActiveCapture, String> {
    unsafe {
        let pinned = Arc::new(PinnedLoopbackActivation::new(pid));
        let pv_ptr = pinned.propvariant_ptr();

        let (tx, rx) = mpsc::sync_channel::<()>(1);
        let handler: IActivateAudioInterfaceCompletionHandler = ActivationHandler {
            tx: Mutex::new(Some(tx)),
            _pinned_params: pinned.clone(),
        }
        .into();

        let op = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(pv_ptr),
            &handler,
        )
        .map_err(|e| format!("ActivateAudioInterfaceAsync failed: {e}"))?;

        if rx
            .recv_timeout(Duration::from_millis(ACTIVATE_TIMEOUT_MS))
            .is_err()
        {
            return Err("ActivateAudioInterfaceAsync timed out".to_string());
        }

        let mut hr = windows::core::HRESULT(0);
        let mut activated = None;
        op.GetActivateResult(&mut hr, &mut activated)
            .map_err(|e| format!("GetActivateResult failed: {e}"))?;
        if hr.is_err() {
            return Err(format!("Process loopback activation HR={hr:?}"));
        }
        let unk = activated.ok_or_else(|| "Activation returned null IUnknown".to_string())?;
        let client: IAudioClient = unk
            .cast()
            .map_err(|e| format!("Cast to IAudioClient failed: {e}"))?;

        let block_align = CAPTURE_CHANNELS * 4;
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT_TAG,
            nChannels: CAPTURE_CHANNELS,
            nSamplesPerSec: CAPTURE_SAMPLE_RATE,
            nAvgBytesPerSec: CAPTURE_SAMPLE_RATE * block_align as u32,
            nBlockAlign: block_align,
            wBitsPerSample: 32,
            cbSize: 0,
        };

        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        // 40ms shared buffer (400_000 * 100ns)
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 400_000, 0, &fmt, None)
            .map_err(|e| format!("IAudioClient::Initialize failed: {e}"))?;

        let cap_event = OwnedHandle::create_event(false)
            .ok_or_else(|| "CreateEventW failed for WASAPI capture".to_string())?;
        client
            .SetEventHandle(cap_event.raw())
            .map_err(|e| format!("IAudioClient::SetEventHandle failed: {e}"))?;

        let capture: IAudioCaptureClient = client
            .GetService()
            .map_err(|e| format!("GetService<IAudioCaptureClient> failed: {e}"))?;
        client
            .Start()
            .map_err(|e| format!("IAudioClient::Start failed: {e}"))?;

        Ok(ActiveCapture {
            client,
            capture,
            cap_event,
            proc_handle: open_process_sync_handle(pid),
            last_packet_at: Instant::now(),
            pid,
            app_label,
        })
    }
}

fn compute_drop_shift_at(map: &LyricTimeMap, media_t: f64) -> f64 {
    let base_off = map.offset_ms as f64 / 1000.0;
    let eff_off = map.media_to_lyric_unclamped(media_t) - media_t;
    eff_off - base_off
}

struct ActiveDspRuntime {
    seek_epoch: u64,
    session: DspTrackSession,
    prosody: ProsodyTracker,
    frontend: VocalFrontEnd,
    aligner: Option<LiveDspAligner>,
    pause_gate: VocalPauseGate,
    plain_pacer: Option<PlainVocalPacer>,
    word_learner: Option<SyllableWordLearner>,
    audible_progress_sent: bool,
    last_audible_progress_sec: f64,
    monitor: crate::alignment_monitor::AlignmentMonitor,
    session_time_map: LyricTimeMap,
    drop_shift_sec: f64,
    active_offset_sec: f64,
    clock_anchor_sec: f64,
    clock_anchor_instant: Instant,
    playback_rate: f64,
    last_plain_emit: Instant,
    frames_scratch: Vec<VocalFrame>,
    silence_scratch: Vec<f32>,
}

impl ActiveDspRuntime {
    fn new(session: DspTrackSession) -> Self {
        let now = Instant::now();
        let initial_offset_sec = if session.initial_offset_sec.is_finite() {
            session.initial_offset_sec
        } else {
            0.0
        };
        let playback_rate = if session.playback_rate.is_finite() && session.playback_rate > 0.05 {
            session.playback_rate.clamp(0.25, 4.0)
        } else {
            1.0
        };

        let aligner = match session.mode {
            DspSessionMode::LiveAlignOnly | DspSessionMode::LiveAlignAndLearn => {
                let tpl = VocalMaskTemplate::from_lines(&session.lines, session.duration_sec);
                let first_line_start = session
                    .lines
                    .first()
                    .map(|l| l.start_time)
                    .unwrap_or(0.0);
                Some(LiveDspAligner::new(
                    tpl,
                    first_line_start,
                    initial_offset_sec,
                    session.start_in_mid_mode,
                ))
            }
            DspSessionMode::PlainPace
            | DspSessionMode::WordLearnOnly
            | DspSessionMode::ProsodyOnly { .. } => None,
        };

        let plain_pacer = match session.mode {
            DspSessionMode::PlainPace => {
                let lyric_span = session
                    .lines
                    .last()
                    .map(|l| l.end_time)
                    .unwrap_or(session.duration_sec)
                    .max(10.0);
                let mut pacer = PlainVocalPacer::new(lyric_span, session.duration_sec.max(10.0));
                if session.media_anchor_sec > 1.5 {
                    pacer.reset_for_seek(session.media_anchor_sec);
                }
                Some(pacer)
            }
            DspSessionMode::LiveAlignOnly
            | DspSessionMode::LiveAlignAndLearn
            | DspSessionMode::WordLearnOnly
            | DspSessionMode::ProsodyOnly { .. } => None,
        };

        let word_learner = match session.mode {
            DspSessionMode::LiveAlignAndLearn | DspSessionMode::WordLearnOnly => {
                Some(SyllableWordLearner::new(
                    session.lines.clone(),
                    session.words_per_line.clone(),
                    &session.learned_confidences,
                ))
            }
            DspSessionMode::LiveAlignOnly
            | DspSessionMode::PlainPace
            | DspSessionMode::ProsodyOnly { .. } => None,
        };

        let mut session_time_map = LyricTimeMap {
            offset_ms: (initial_offset_sec * 1000.0).round() as i32,
            lyric_rate: LyricTimeMap::sanitize_lyric_rate(session.lyric_rate),
            anchors: session.anchors.clone(),
            ..Default::default()
        };
        session_time_map.auto_synced = true;

        let speech = matches!(
            session.mode,
            DspSessionMode::ProsodyOnly { is_speech: true }
        );
        Self {
            seek_epoch: 0,
            clock_anchor_sec: session.media_anchor_sec.max(0.0),
            clock_anchor_instant: now,
            playback_rate,
            monitor: Default::default(),
            session_time_map,
            drop_shift_sec: 0.0,
            active_offset_sec: initial_offset_sec,
            session,
            prosody: ProsodyTracker::new(speech),
            frontend: if speech {
                VocalFrontEnd::new_with_mode(CAPTURE_SAMPLE_RATE, true)
            } else {
                VocalFrontEnd::new(CAPTURE_SAMPLE_RATE)
            },
            aligner,
            pause_gate: VocalPauseGate::new(),
            plain_pacer,
            word_learner,
            audible_progress_sent: false,
            last_audible_progress_sec: 0.0,
            last_plain_emit: now - Duration::from_secs(1),
            frames_scratch: Vec::with_capacity(32),
            silence_scratch: Vec::new(),
        }
    }

    fn current_media_t(&self) -> f64 {
        let elapsed = self.clock_anchor_instant.elapsed().as_secs_f64();
        let t = self.clock_anchor_sec + elapsed * self.playback_rate;
        if self.session.duration_sec > 5.0 {
            t.min(self.session.duration_sec)
        } else {
            t
        }
    }

    fn sync_clock(
        &mut self,
        media_t: f64,
        playback_rate: f64,
        is_seek: bool,
        event_tx: &WakeSender<DspSyncEvent>,
    ) {
        if !media_t.is_finite() || media_t < 0.0 {
            return;
        }
        let est = self.current_media_t();
        if playback_rate.is_finite() && playback_rate > 0.05 {
            self.playback_rate = playback_rate.clamp(0.25, 4.0);
        }
        let large_jump = is_seek || (media_t - est).abs() > 0.75;
        if large_jump {
            self.monitor = Default::default();
            self.prosody.reset();
            self.frontend = VocalFrontEnd::new_with_mode(
                CAPTURE_SAMPLE_RATE,
                matches!(
                    self.session.mode,
                    DspSessionMode::ProsodyOnly { is_speech: true }
                ),
            );
            self.clock_anchor_sec = media_t;
            self.clock_anchor_instant = Instant::now();
            let base_off = self.session_time_map.offset_ms as f64 / 1000.0;
            self.drop_shift_sec = compute_drop_shift_at(&self.session_time_map, media_t);
            self.active_offset_sec = base_off + self.drop_shift_sec;
            if let Some(ref mut aln) = self.aligner {
                aln.reset_for_seek(self.active_offset_sec, media_t);
            }
            if let Some(ev) = self.pause_gate.reset_returning_release() {
                let _ = event_tx.send(DspSyncEvent::PauseGate {
                    track_gen: self.session.track_gen,
                    event: ev,
                });
            }
            if let Some(ref mut pacer) = self.plain_pacer {
                pacer.reset_for_seek(media_t);
            }
            if let Some(ref mut learner) = self.word_learner {
                learner.reset_active_line();
            }
        } else {
            // Keep local media_t monotonic on minor periodic heartbeat syncs (never rewind <100ms jitter)
            self.clock_anchor_sec = media_t.max(est);
            self.clock_anchor_instant = Instant::now();
        }
    }

    fn process_vocal_frame(&mut self, frame: VocalFrame, event_tx: &WakeSender<DspSyncEvent>) {
        let track_gen = self.session.track_gen;
        let hop_dt = scaled_hop_dt_sec(self.playback_rate);
        if let Some(ref mut pacer) = self.plain_pacer {
            let pos = pacer.update(frame, hop_dt);
            let now = Instant::now();
            if now.duration_since(self.last_plain_emit) >= Duration::from_millis(100) {
                self.last_plain_emit = now;
                let _ = event_tx.send(DspSyncEvent::PlainPos {
                    track_gen,
                    lyric_sec: pos,
                });
            }
            return;
        }

        if self.aligner.is_some() {
            let pending_update = self.aligner.as_mut().and_then(|aln| aln.push_frame(frame));
            if let Some(update) = pending_update {
                self.apply_aligner_lock_update(update, frame.media_t, event_tx);
            }

            let mapped_lyric_t = self.session_time_map.media_to_lyric(frame.media_t);
            let lyric_expects = self
                .aligner
                .as_ref()
                .is_some_and(|aln| aln.template().expects_vocal_at(mapped_lyric_t));
            let next_idx = self
                .session
                .lines
                .partition_point(|l| l.start_time <= mapped_lyric_t);
            let next_start = self.session.lines.get(next_idx).map(|l| l.start_time);

            if let Some(ev) =
                self.pause_gate
                    .update(frame, mapped_lyric_t, lyric_expects, next_start)
            {
                if let PauseGateEvent::Release {
                    drop_anchor: Some((ds, de, hl)),
                } = ev
                {
                    self.apply_drop_anchor_release(ds, de, hl);
                }
                let _ = event_tx.send(DspSyncEvent::PauseGate {
                    track_gen,
                    event: ev,
                });
            }
        }

        let can_learn = self.session.mode == DspSessionMode::WordLearnOnly
            || self
                .aligner
                .as_ref()
                .is_some_and(LiveDspAligner::is_aligned);
        if can_learn && !self.monitor.blocked {
            if let Some(ref mut learner) = self.word_learner {
                let mapped_lyric_t = self.session_time_map.media_to_lyric(frame.media_t);
                let pause_holding = self.pause_gate.active_hold_lyric_sec().is_some();
                if let Some(update) = learner.push_frame(frame, mapped_lyric_t, pause_holding) {
                    let _ = event_tx.send(DspSyncEvent::LineWordsLearned {
                        track_gen,
                        seek_epoch: self.seek_epoch,
                        update,
                        audible_sec: learner.audible_sec(),
                    });
                }
                let cur_audible = learner.audible_sec();
                let crossed_min =
                    !self.audible_progress_sent && cur_audible >= DSP_WORD_CACHE_MIN_AUDIBLE_SEC;
                let periodic_due =
                    cur_audible - self.last_audible_progress_sec >= DSP_AUDIBLE_PROGRESS_INTERVAL_SEC;
                if crossed_min || periodic_due {
                    if cur_audible >= DSP_WORD_CACHE_MIN_AUDIBLE_SEC {
                        self.audible_progress_sent = true;
                    }
                    self.last_audible_progress_sec = cur_audible;
                    let _ = event_tx.send(DspSyncEvent::AudibleProgress {
                        track_gen,
                        audible_sec: cur_audible,
                    });
                }
            }
        }
    }

    fn apply_aligner_lock_update(
        &mut self,
        mut update: DspLockUpdate,
        at_media_t: f64,
        event_tx: &WakeSender<DspSyncEvent>,
    ) {
        let prev_eff = self.active_offset_sec;
        let delta = (update.offset_sec - prev_eff).abs();
        self.active_offset_sec = update.offset_sec;
        self.drop_shift_sec = compute_drop_shift_at(&self.session_time_map, at_media_t);
        let new_base_offset_sec = update.offset_sec - self.drop_shift_sec;
        self.session_time_map.offset_ms = (new_base_offset_sec * 1000.0).round() as i32;
        update.offset_sec = new_base_offset_sec;
        if delta > 0.15 {
            if let Some(ref mut learner) = self.word_learner {
                learner.reset_active_line();
            }
        }
        self.monitor = Default::default();
        let _ = event_tx.send(DspSyncEvent::LockUpdated {
            track_gen: self.session.track_gen,
            update,
        });
    }

    fn apply_drop_anchor_release(&mut self, ds: f64, de: f64, hl: f64) {
        self.session_time_map.add_session_drop_anchor_pair(ds, de, hl);
        let base_off = self.session_time_map.offset_ms as f64 / 1000.0;
        let post_drop_eff = hl - de;
        self.drop_shift_sec = post_drop_eff - base_off;
        self.active_offset_sec = post_drop_eff;
        if let Some(ref mut aln) = self.aligner {
            aln.reset_for_seek(self.active_offset_sec, de);
        }
        if let Some(ref mut learner) = self.word_learner {
            learner.reset_active_line();
        }
        self.monitor = Default::default();
    }

    fn step_frame(&mut self, frame: VocalFrame, event_tx: &WakeSender<DspSyncEvent>) {
        if self.aligner.as_ref().is_none_or(LiveDspAligner::is_aligned) {
            if let Some(delta) =
                self.monitor
                    .push(frame, &self.session_time_map, &self.session.monitor_spans)
            {
                let _ = event_tx.send(DspSyncEvent::DriftWarning {
                    track_gen: self.session.track_gen,
                    delta,
                });
            }
        }
        if !matches!(self.session.mode, DspSessionMode::ProsodyOnly { .. }) {
            self.process_vocal_frame(frame, event_tx);
        }
    }

    fn process_pcm_chunk(
        &mut self,
        interleaved: &[f32],
        prosody_slot: &AtomicU64,
        event_tx: &WakeSender<DspSyncEvent>,
    ) {
        // Subtract ~30ms capture latency to align features cleanly with playback clock
        let end_media_t = (self.current_media_t() - 0.03).max(0.0);
        let mut frames = std::mem::take(&mut self.frames_scratch);
        frames.clear();
        self.frontend
            .push_stereo_interleaved(interleaved, end_media_t, &mut frames);

        let mut latest = None;
        for &frame in &frames {
            latest = Some(self.prosody.update(frame));
            self.step_frame(frame, event_tx);
        }
        if let Some(p) = latest {
            store_prosody(prosody_slot, p);
        }
        self.frames_scratch = frames;
    }
}

fn drain_capture_packets(
    cap: &mut ActiveCapture,
    rt: &mut ActiveDspRuntime,
    prosody_slot: &AtomicU64,
    event_tx: &WakeSender<DspSyncEvent>,
) -> Result<bool, windows::core::Error> {
    let mut got_any = false;
    unsafe {
        loop {
            let pkt_frames = cap.capture.GetNextPacketSize()?;
            if pkt_frames == 0 {
                break;
            }
            got_any = true;
            cap.last_packet_at = Instant::now();
            let mut data_ptr = std::ptr::null_mut();
            let mut num_frames = 0u32;
            let mut flags = 0u32;
            cap.capture
                .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)?;

            let sample_count = (num_frames as usize) * (CAPTURE_CHANNELS as usize);
            if sample_count > 0 {
                if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null() {
                    let mut zeros = std::mem::take(&mut rt.silence_scratch);
                    if zeros.len() < sample_count {
                        zeros.resize(sample_count, 0.0);
                    }
                    rt.process_pcm_chunk(&zeros[..sample_count], prosody_slot, event_tx);
                    rt.silence_scratch = zeros;
                } else {
                    let slice = std::slice::from_raw_parts(data_ptr.cast::<f32>(), sample_count);
                    rt.process_pcm_chunk(slice, prosody_slot, event_tx);
                }
            }

            cap.capture.ReleaseBuffer(num_frames)?;
        }
    }
    Ok(got_any)
}

fn emit_state(
    last_state: &mut AudioCaptureState,
    track_gen: u64,
    next: AudioCaptureState,
    event_tx: &WakeSender<DspSyncEvent>,
) {
    if *last_state != next {
        *last_state = next.clone();
        let _ = event_tx.send(DspSyncEvent::StateChanged {
            track_gen,
            state: next,
        });
    }
}

fn audio_worker_main(
    ctrl: Arc<SharedControl>,
    prosody_slot: Arc<AtomicU64>,
    event_tx: WakeSender<DspSyncEvent>,
) {
    let _com = ComMtaGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() });
    let os_supported = is_process_loopback_supported_os();
    let mut last_state = AudioCaptureState::Idle;
    let mut runtime: Option<ActiveDspRuntime> = None;
    let mut active_cap: Option<ActiveCapture> = None;
    let mut cmds = Vec::with_capacity(8);

    loop {
        cmds.clear();
        ctrl.drain(&mut cmds);

        let mut should_exit = false;
        let mut need_reattach = false;

        for cmd in cmds.drain(..) {
            match cmd {
                CaptureCmd::Shutdown => {
                    store_prosody(&prosody_slot, Default::default());
                    should_exit = true;
                    break;
                }
                CaptureCmd::StopCapture => {
                    active_cap = None;
                    runtime = None;
                    store_prosody(&prosody_slot, Default::default());
                    emit_state(&mut last_state, 0, AudioCaptureState::Idle, &event_tx);
                }
                CaptureCmd::Resume => {
                    if let Some(rt) = runtime.as_mut() {
                        rt.prosody.reset()
                    }
                    active_cap = None;
                    store_prosody(&prosody_slot, Default::default());
                    if runtime.is_some() {
                        need_reattach = true;
                    }
                }
                CaptureCmd::StartSession(sess) => {
                    store_prosody(&prosody_slot, Default::default());
                    let same_target = active_cap.is_some()
                        && runtime.as_ref().is_some_and(|r| {
                            r.session.smtc_app_id.eq_ignore_ascii_case(&sess.smtc_app_id)
                                && r.session.ext_driving == sess.ext_driving
                        });
                    let new_gen = sess.track_gen;
                    runtime = Some(ActiveDspRuntime::new(*sess));
                    if !same_target {
                        // The new generation needs a state event even if the app label is unchanged.
                        last_state = AudioCaptureState::Idle;
                        active_cap = None;
                        need_reattach = true;
                    } else if let Some(ref cap) = active_cap {
                        // Notify UI with new track_gen so reused player sessions refresh status badge cleanly
                        let _ = event_tx.send(DspSyncEvent::StateChanged {
                            track_gen: new_gen,
                            state: AudioCaptureState::Listening {
                                app_label: cap.app_label.clone(),
                            },
                        });
                    }
                }
                CaptureCmd::SyncClock {
                    track_gen,
                    seek_epoch,
                    media_t,
                    playback_rate,
                    is_seek,
                } => {
                    if let Some(ref mut rt) = runtime {
                        if rt.session.track_gen == track_gen {
                            if is_seek || (media_t - rt.current_media_t()).abs() > 0.75 {
                                store_prosody(&prosody_slot, Default::default());
                            }
                            rt.seek_epoch = seek_epoch;
                            rt.sync_clock(media_t, playback_rate, is_seek, &event_tx);
                        }
                    }
                }
            }
        }

        if should_exit {
            drop(active_cap.take());
            store_prosody(&prosody_slot, Default::default());
            break;
        }

        // Parked at 0% CPU whenever no DSP session is active
        let Some(ref mut rt) = runtime else {
            unsafe {
                let _ = WaitForSingleObject(ctrl.wake.raw(), INFINITE);
            }
            continue;
        };

        let cur_gen = rt.session.track_gen;

        if !os_supported {
            active_cap = None;
            store_prosody(&prosody_slot, Default::default());
            emit_state(
                &mut last_state,
                cur_gen,
                AudioCaptureState::StandbyUnsupportedOs,
                &event_tx,
            );
            unsafe {
                let _ = WaitForSingleObject(ctrl.wake.raw(), INFINITE);
            }
            continue;
        }

        // Strictly resolve target process tree PID — NEVER fall back to global system loopback!
        if active_cap.is_none() || need_reattach {
            active_cap = None;
            match resolve_target_process_pid(&rt.session.smtc_app_id, rt.session.ext_driving) {
                Some((pid, label)) => match open_process_loopback_capture(pid, label.clone()) {
                    Ok(cap) => {
                        logger::log_info(&format!(
                            "Audio DSP attached process-tree loopback: {label} (PID={pid})"
                        ));
                        emit_state(
                            &mut last_state,
                            cur_gen,
                            AudioCaptureState::Listening {
                                app_label: cap.app_label.clone(),
                            },
                            &event_tx,
                        );
                        active_cap = Some(cap);
                    }
                    Err(err) => {
                        logger::log_warn(&format!(
                            "Audio DSP process-tree loopback failed for {label} (PID={pid}): {err}"
                        ));
                        store_prosody(&prosody_slot, Default::default());
                        emit_state(
                            &mut last_state,
                            cur_gen,
                            AudioCaptureState::StandbyNoTarget,
                            &event_tx,
                        );
                    }
                },
                None => {
                    store_prosody(&prosody_slot, Default::default());
                    emit_state(
                        &mut last_state,
                        cur_gen,
                        AudioCaptureState::StandbyNoTarget,
                        &event_tx,
                    );
                }
            }
        }

        let Some(ref mut cap) = active_cap else {
            // 0% CPU standby wait; retry target PID resolution every 5s or immediately on next command
            unsafe {
                let _ = WaitForSingleObject(ctrl.wake.raw(), RETRY_STANDBY_MS);
            }
            continue;
        };

        let wait_res = if let Some(ref ph) = cap.proc_handle {
            let handles = [ctrl.wake.raw(), cap.cap_event.raw(), ph.raw()];
            unsafe { WaitForMultipleObjects(&handles, false, 250) }
        } else {
            let handles = [ctrl.wake.raw(), cap.cap_event.raw()];
            unsafe { WaitForMultipleObjects(&handles, false, 250) }
        };

        if wait_res == WAIT_OBJECT_0 {
            // Control command arrived; handle immediately at top of loop
            continue;
        }
        if cap.proc_handle.is_some() && wait_res.0 == WAIT_OBJECT_0.0 + 2 {
            logger::log_info(&format!(
                "Audio DSP target process exited: {} (PID={}); detaching cleanly",
                cap.app_label, cap.pid
            ));
            active_cap = None;
            store_prosody(&prosody_slot, Default::default());
            emit_state(
                &mut last_state,
                cur_gen,
                AudioCaptureState::StandbyNoTarget,
                &event_tx,
            );
            continue;
        }
        if wait_res.0 == WAIT_OBJECT_0.0 + 1 || wait_res == WAIT_TIMEOUT {
            match drain_capture_packets(cap, rt, &prosody_slot, &event_tx) {
                Ok(got_any) => {
                    if !got_any
                        && should_zero_stale_energy(cap.last_packet_at.elapsed().as_millis() as u64)
                    {
                        rt.prosody.clear_output();
                        store_prosody(&prosody_slot, Default::default());
                    }
                }
                Err(err) => {
                    if err.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                        logger::log_info(
                            "Audio DSP capture device invalidated; detaching to re-resolve",
                        );
                    } else {
                        logger::log_warn(&format!(
                            "Audio DSP capture error on {} (PID={}): {err}",
                            cap.app_label, cap.pid
                        ));
                    }
                    active_cap = None;
                    store_prosody(&prosody_slot, Default::default());
                    emit_state(
                        &mut last_state,
                        cur_gen,
                        AudioCaptureState::StandbyNoTarget,
                        &event_tx,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn prosody_only_publishes_without_timing_events() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
        let wake = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
        let mut rt = ActiveDspRuntime::new(DspTrackSession {
            track_gen: 1,
            smtc_app_id: "chrome.exe".into(),
            ext_driving: true,
            mode: DspSessionMode::ProsodyOnly { is_speech: true },
            lyric_rate: 1.,
            anchors: vec![],
            words_per_line: vec![],
            monitor_spans: vec![],
            learned_confidences: HashMap::new(),
            duration_sec: 120.,
            initial_offset_sec: 0.,
            start_in_mid_mode: false,
            media_anchor_sec: 0.,
            playback_rate: 1.,
            lines: vec![],
        });
        assert!(rt.aligner.is_none() && rt.word_learner.is_none() && rt.plain_pacer.is_none());
        let slot = AtomicU64::new(0);
        let samples: Vec<_> = (0..9600)
            .flat_map(|i| {
                let x = 0.3
                    * (i as f32 * std::f32::consts::TAU * 440. / CAPTURE_SAMPLE_RATE as f32).sin();
                [x, x]
            })
            .collect();
        rt.process_pcm_chunk(&samples, &slot, &wake);
        assert!(crate::prosody::load_prosody(&slot).speech_energy > 0.2);
        rt.sync_clock(40., 1., true, &wake);
        rt.process_pcm_chunk(&[0.; 4096], &slot, &wake);
        assert_eq!(crate::prosody::load_prosody(&slot), Default::default());
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn test_word_learn_only_mode_never_emits_lock_updated_and_learns_lines() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
        let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));

        let line = SyncedLine {
            start_time: 10.0,
            end_time: 12.4,
            text: "one two three four".to_string(),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 4,
        };
        let words_per_line = vec![vec![
            "one".to_string(),
            "two".to_string(),
            "three".to_string(),
            "four".to_string(),
        ]];
        let session = DspTrackSession {
            track_gen: 7,
            smtc_app_id: "chrome.exe".to_string(),
            ext_driving: true,
            mode: DspSessionMode::WordLearnOnly,
            lyric_rate: 1.0,
            anchors: Vec::new(),
            words_per_line,
            monitor_spans: vec![],
            learned_confidences: HashMap::new(),
            duration_sec: 120.0,
            initial_offset_sec: -3.0,
            start_in_mid_mode: false,
            media_anchor_sec: 0.0,
            playback_rate: 1.0,
            lines: vec![line],
        };

        let mut rt = ActiveDspRuntime::new(session);
        assert!(rt.aligner.is_none());
        assert!(rt.plain_pacer.is_none());
        assert!(rt.word_learner.is_some());

        // Stream 22.0s of 50 Hz frames (1100 hops). With offset = -3.0s, lyric [10.0, 12.4]
        // maps to media_t [13.0, 15.4], with four sharp onset peaks at 13.0, 13.6, 14.2, 14.8.
        let peak_times = [13.0f64, 13.6, 14.2, 14.8];
        for i in 0..1100 {
            let media_t = i as f64 * 0.02;
            let in_line = (12.8..=15.6).contains(&media_t);
            let is_peak = peak_times.iter().any(|&pt| (media_t - pt).abs() < 0.009);
            let frame = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t,
                is_audible_audio: true,
                vocal_prob: if in_line { 0.88 } else { 0.65 },
                vocal_energy: if in_line { 0.7 } else { 0.3 },
                onset_flux: if is_peak { 0.8 } else { 0.02 },
            };
            rt.process_vocal_frame(frame, &wake_tx);
        }

        let mut learned = Vec::new();
        let mut audible_progress = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            match ev {
                DspSyncEvent::LockUpdated { .. } => {
                    panic!("WordLearnOnly must never emit LockUpdated");
                }
                DspSyncEvent::PauseGate { .. } => {
                    panic!("WordLearnOnly must never emit PauseGate");
                }
                DspSyncEvent::PlainPos { .. } => {
                    panic!("WordLearnOnly must never emit PlainPos");
                }
                DspSyncEvent::LineWordsLearned {
                    track_gen,
                    seek_epoch: _,
                    update,
                    audible_sec,
                } => {
                    learned.push((track_gen, update, audible_sec));
                }
                DspSyncEvent::AudibleProgress {
                    track_gen,
                    audible_sec,
                } => {
                    audible_progress.push((track_gen, audible_sec));
                }
                DspSyncEvent::StateChanged { .. } | DspSyncEvent::DriftWarning { .. } => {}
            }
        }

        assert_eq!(learned.len(), 1, "expected 1 LineWordsLearned event");
        assert_eq!(learned[0].0, 7);
        assert_eq!(learned[0].1.line_idx, 0);
        assert_eq!(learned[0].1.timing.words.len(), 4);
        assert!(learned[0].1.timing.confidence >= 0.62);
        assert!(learned[0].2 >= 15.0);

        assert!(
            audible_progress.len() >= 10,
            "AudibleProgress must emit periodically (~2s) during 22s playback, got {}",
            audible_progress.len()
        );
        for pair in audible_progress.windows(2) {
            assert_eq!(pair[0].0, 7);
            assert!(pair[1].1 > pair[0].1, "AudibleProgress must be strictly increasing");
        }
        assert_eq!(audible_progress.last().unwrap().0, 7);
        assert!(audible_progress.last().unwrap().1 >= 20.0);
    }

    #[test]
    fn test_post_drop_lock_update_does_not_double_apply_drop_offset() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
        let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
        let session = DspTrackSession {
            track_gen: 11,
            smtc_app_id: "chrome.exe".to_string(),
            ext_driving: true,
            mode: DspSessionMode::LiveAlignOnly,
            duration_sec: 180.0,
            initial_offset_sec: 0.0,
            lyric_rate: 1.0,
            anchors: Vec::new(),
            start_in_mid_mode: false,
            media_anchor_sec: 50.0,
            playback_rate: 1.0,
            lines: vec![SyncedLine {
                start_time: 10.0,
                end_time: 14.0,
                text: "test line".to_string(),
                secondary: None,
                word_start_idx: 0,
                word_end_idx: 0,
            }],
            words_per_line: Vec::new(),
            monitor_spans: vec![],
            learned_confidences: HashMap::new(),
        };

        let mut rt = ActiveDspRuntime::new(session);
        // 12s DJ drop: media [50.0, 62.0] holds lyric at 50.0 (post-drop effective offset = -12.0s)
        rt.apply_drop_anchor_release(50.0, 62.0, 50.0);
        // Aligner emits +0.25s micro-refinement relative to -12.0s => -11.75s
        rt.apply_aligner_lock_update(
            DspLockUpdate {
                offset_sec: -11.75,
                confidence: 0.85,
                kind: crate::dsp_sync::DspLockKind::MidRefinement,
            },
            80.0,
            &wake_tx,
        );

        assert_eq!(rt.session_time_map.offset_ms, 250);
        assert!(
            (rt.session_time_map.media_to_lyric(80.0) - 68.25).abs() < 1e-6,
            "expected media_to_lyric(80.0) == 68.25, got {}",
            rt.session_time_map.media_to_lyric(80.0)
        );
        match rx.try_recv().expect("expected LockUpdated event") {
            DspSyncEvent::LockUpdated { track_gen, update } => {
                assert_eq!(track_gen, 11);
                assert!(
                    (update.offset_sec - 0.25).abs() < 1e-6,
                    "expected LockUpdated.offset_sec == 0.25, got {}",
                    update.offset_sec
                );
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn test_post_drop_seek_near_zero_and_mid_drop_does_not_corrupt_offset() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
        let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
        let make_session = |initial_offset_sec: f64| DspTrackSession {
            track_gen: 12,
            smtc_app_id: "chrome.exe".to_string(),
            ext_driving: true,
            mode: DspSessionMode::LiveAlignOnly,
            duration_sec: 180.0,
            initial_offset_sec,
            lyric_rate: 1.0,
            anchors: Vec::new(),
            start_in_mid_mode: true,
            media_anchor_sec: 50.0,
            playback_rate: 1.0,
            lines: vec![SyncedLine {
                start_time: 10.0,
                end_time: 14.0,
                text: "test line".to_string(),
                secondary: None,
                word_start_idx: 0,
                word_end_idx: 0,
            }],
            words_per_line: Vec::new(),
            monitor_spans: vec![],
            learned_confidences: HashMap::new(),
        };

        // Case 1: negative offset (-5.0s) + session drop [50..62] holding 45.0, then seek back to t=0.0.
        // media_to_lyric(0.0) clamps -5.0 to 0.0, which MUST NOT corrupt drop_shift_sec to +5.0!
        let mut rt = ActiveDspRuntime::new(make_session(-5.0));
        rt.apply_drop_anchor_release(50.0, 62.0, 45.0);
        rt.sync_clock(0.0, 1.0, true, &wake_tx);
        assert!(
            rt.drop_shift_sec.abs() < 1e-6,
            "seek near t=0 with negative offset must have 0.0 drop_shift_sec, got {}",
            rt.drop_shift_sec
        );
        assert!(
            (rt.active_offset_sec - (-5.0)).abs() < 1e-6,
            "seek near t=0 must keep active_offset_sec == -5.0, got {}",
            rt.active_offset_sec
        );
        rt.apply_aligner_lock_update(
            DspLockUpdate {
                offset_sec: -5.0,
                confidence: 0.85,
                kind: crate::dsp_sync::DspLockKind::MidRefinement,
            },
            15.0,
            &wake_tx,
        );
        assert_eq!(rt.session_time_map.offset_ms, -5000);

        // Case 2: seek into the interior of a session drop [50..62] at t=55.0, then lock post-drop at t=80.0.
        let mut rt2 = ActiveDspRuntime::new(make_session(0.0));
        rt2.apply_drop_anchor_release(50.0, 62.0, 50.0);
        rt2.sync_clock(55.0, 1.0, true, &wake_tx);
        rt2.apply_aligner_lock_update(
            DspLockUpdate {
                offset_sec: -12.0,
                confidence: 0.85,
                kind: crate::dsp_sync::DspLockKind::MidRefinement,
            },
            80.0,
            &wake_tx,
        );
        assert_eq!(
            rt2.session_time_map.offset_ms, 0,
            "post-drop lock after mid-drop seek must NOT bake partial drop shift into offset_ms"
        );
        assert!((rt2.session_time_map.media_to_lyric(80.0) - 68.0).abs() < 1e-6);
        let _ = rx.try_recv();
    }

    #[test]
    fn test_audible_progress_emits_periodically_for_fragmented_12s_segment() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
        let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
        let session = DspTrackSession {
            track_gen: 12,
            smtc_app_id: "chrome.exe".to_string(),
            ext_driving: true,
            mode: DspSessionMode::WordLearnOnly,
            duration_sec: 120.0,
            initial_offset_sec: 0.0,
            lyric_rate: 1.0,
            anchors: Vec::new(),
            start_in_mid_mode: false,
            media_anchor_sec: 0.0,
            playback_rate: 1.0,
            lines: Vec::new(),
            words_per_line: Vec::new(),
            monitor_spans: vec![],
            learned_confidences: HashMap::new(),
        };

        let mut rt = ActiveDspRuntime::new(session);
        // 12.2s of 50Hz audible frames (610 hops)
        for i in 0..610 {
            let frame = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: i as f64 * 0.02,
                is_audible_audio: true,
                vocal_prob: 0.65,
                vocal_energy: 0.4,
                onset_flux: 0.02,
            };
            rt.process_vocal_frame(frame, &wake_tx);
        }

        let mut progress = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if let DspSyncEvent::AudibleProgress {
                track_gen,
                audible_sec,
            } = ev
            {
                assert_eq!(track_gen, 12);
                progress.push(audible_sec);
            }
        }
        assert!(
            !progress.is_empty(),
            "expected periodic AudibleProgress events during 12s segment"
        );
        let max_reported = progress.iter().copied().fold(0.0f64, f64::max);
        assert!(
            max_reported >= 12.0,
            "expected max reported audible_sec >= 12.0, got {max_reported}"
        );
    }

    #[test]
    fn monitor_waits_for_aligner_lock_and_resets_on_lock_update() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
        let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
        let spans = vec![
            (1., 2.1),
            (3., 4.7),
            (6., 7.2),
            (8., 9.4),
            (11., 11.9),
            (13., 15.),
            (16., 16.6),
        ];
        let lines = spans
            .iter()
            .enumerate()
            .map(|(i, &(s, e))| SyncedLine {
                start_time: s,
                end_time: e,
                text: format!("line {i}"),
                secondary: None,
                word_start_idx: 0,
                word_end_idx: 0,
            })
            .collect();
        let session = DspTrackSession {
            track_gen: 21,
            smtc_app_id: "Spotify.exe".into(),
            ext_driving: false,
            mode: DspSessionMode::LiveAlignAndLearn,
            duration_sec: 120.0,
            initial_offset_sec: 0.0,
            lyric_rate: 1.0,
            anchors: Vec::new(),
            start_in_mid_mode: false,
            media_anchor_sec: 0.0,
            playback_rate: 1.0,
            lines,
            words_per_line: Vec::new(),
            monitor_spans: spans.clone(),
            learned_confidences: HashMap::new(),
        };
        let mut rt = ActiveDspRuntime::new(session);
        // Feed 17s of shifted vocal frames BEFORE the aligner has locked
        for i in 0..850 {
            let t = i as f64 / 50.0;
            let on = spans.iter().any(|(a, b)| *a <= t - 1.6 && t - 1.6 < *b);
            let frame = VocalFrame {
                media_t: t,
                vocal_prob: if on { 0.95 } else { 0.05 },
                is_audible_audio: true,
                ..Default::default()
            };
            if rt.aligner.as_ref().is_some_and(LiveDspAligner::is_aligned) {
                break;
            }
            rt.step_frame(frame, &wake_tx);
        }
        let mut saw_premature_drift = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, DspSyncEvent::DriftWarning { .. }) {
                saw_premature_drift = true;
            }
        }
        assert!(
            !saw_premature_drift && !rt.monitor.blocked,
            "monitor must not emit DriftWarning or block word learning before LiveDspAligner locks"
        );

        // Even if monitor had previously tripped, applying a fresh lock update must reset it
        rt.monitor.blocked = true;
        rt.apply_aligner_lock_update(
            DspLockUpdate {
                offset_sec: -1.6,
                confidence: 0.9,
                kind: crate::dsp_sync::DspLockKind::IntroLock,
            },
            18.0,
            &wake_tx,
        );
        assert!(
            !rt.monitor.blocked,
            "apply_aligner_lock_update must reset AlignmentMonitor"
        );
    }

    #[test]
    fn repro_dsp1_pause_gate_hijacks_mv_intro_before_intro_lock_and_corrupts_offset() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
        let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));

        // LRC starts at 2.0s with normal 3.6s lines; MV has +18s extra instrumental intro (true_offset = -18.0s)
        let lines: Vec<SyncedLine> = (0..12)
            .map(|i| SyncedLine {
                start_time: 2.0 + i as f64 * 5.0,
                end_time: 5.6 + i as f64 * 5.0,
                text: format!("line {i}"),
                secondary: None,
                word_start_idx: 0,
                word_end_idx: 0,
            })
            .collect();
        let session = DspTrackSession {
            track_gen: 91,
            smtc_app_id: "chrome.exe".to_string(),
            ext_driving: false,
            mode: DspSessionMode::LiveAlignOnly,
            duration_sec: 120.0,
            initial_offset_sec: 0.0,
            lyric_rate: 1.0,
            anchors: Vec::new(),
            start_in_mid_mode: false,
            media_anchor_sec: 0.0,
            playback_rate: 1.0,
            lines: lines.clone(),
            words_per_line: Vec::new(),
            monitor_spans: vec![],
            learned_confidences: HashMap::new(),
        };

        let mut rt = ActiveDspRuntime::new(session);
        let mut saw_premature_drop = false;
        let mut locks = Vec::new();

        // Stream 40s of 50Hz frames: 0..20s instrumental intro, 20..40s singing shifted by -18.0s
        for i in 0..2000 {
            let t = i as f64 * 0.02;
            let singing = t >= 20.0
                && lines
                    .iter()
                    .any(|l| t - 18.0 >= l.start_time && t - 18.0 <= l.end_time);
            let frame = VocalFrame {
                media_t: t,
                is_audible_audio: true,
                vocal_prob: if singing { 0.92 } else { 0.08 },
                vocal_energy: if singing { 0.8 } else { 0.1 },
                ..Default::default()
            };
            rt.process_vocal_frame(frame, &wake_tx);
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    DspSyncEvent::PauseGate {
                        event: PauseGateEvent::Release { drop_anchor: Some(_) },
                        ..
                    } => {
                        saw_premature_drop = true;
                    }
                    DspSyncEvent::LockUpdated { update, .. } => {
                        locks.push(update);
                    }
                    _ => {}
                }
            }
        }

        println!(
            "[REPRO DSP-1] premature_drop={saw_premature_drop} locks={locks:?} persisted_offset_ms={}",
            rt.session_time_map.offset_ms
        );
        // BUG: PauseGate fires during MV intro before IntroLock, kills +/-30s IntroLock,
        // and emits a corrupted base offset (~-2.8s instead of -18.0s)!
        assert!(saw_premature_drop);
        assert!(
            !locks.iter().any(|u| (u.offset_sec - (-18.0)).abs() < 1.0),
            "Expected IntroLock(-18.0) to be hijacked, got locks={locks:?}"
        );
    }

    #[test]
    fn repro_dsp2_speedup_lyric_rate_corrupts_offset_via_compute_drop_shift() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
        let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
        let session = DspTrackSession {
            track_gen: 92,
            smtc_app_id: "chrome.exe".to_string(),
            ext_driving: false,
            mode: DspSessionMode::LiveAlignOnly,
            duration_sec: 180.0,
            initial_offset_sec: 0.0,
            lyric_rate: 1.25, // Speed Up 1.25x (allowed with AutoSyncSource::CrossProvider)
            anchors: Vec::new(),
            start_in_mid_mode: false,
            media_anchor_sec: 0.0,
            playback_rate: 1.0,
            lines: vec![SyncedLine {
                start_time: 10.0,
                end_time: 14.0,
                text: "test".to_string(),
                secondary: None,
                word_start_idx: 0,
                word_end_idx: 0,
            }],
            words_per_line: Vec::new(),
            monitor_spans: vec![],
            learned_confidences: HashMap::new(),
        };

        let mut rt = ActiveDspRuntime::new(session);
        // Even a 0.0s Verified lock at t=20s subtracts compute_drop_shift_at = (1.25-1.0)*20 = +5.0s!
        rt.apply_aligner_lock_update(
            DspLockUpdate {
                offset_sec: 0.0,
                confidence: 0.90,
                kind: crate::dsp_sync::DspLockKind::Verified,
            },
            20.0,
            &wake_tx,
        );
        let ev = rx.try_recv().expect("expected LockUpdated");
        println!(
            "[REPRO DSP-2] 1.25x Verified(0.0s) at t=20s -> drop_shift={:.2}s session_offset_ms={} ev={ev:?}",
            rt.drop_shift_sec, rt.session_time_map.offset_ms
        );
        assert!((rt.drop_shift_sec - 5.0).abs() < 1e-6);
        assert_eq!(rt.session_time_map.offset_ms, -5000);
    }

    #[test]
    fn repro_dsp5_sync_clock_permanently_latches_ahead_on_small_backward_seek() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
        let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
        let session = DspTrackSession {
            track_gen: 93,
            smtc_app_id: "Spotify.exe".to_string(),
            ext_driving: false,
            mode: DspSessionMode::LiveAlignOnly,
            duration_sec: 180.0,
            initial_offset_sec: 0.0,
            lyric_rate: 1.0,
            anchors: Vec::new(),
            start_in_mid_mode: true,
            media_anchor_sec: 20.0,
            playback_rate: 1.0,
            lines: Vec::new(),
            words_per_line: Vec::new(),
            monitor_spans: vec![],
            learned_confidences: HashMap::new(),
        };

        let mut rt = ActiveDspRuntime::new(session);
        // Rebuffer stall or 0.6s backward seek without is_seek=true (|delta| <= 0.75s)
        rt.sync_clock(19.4, 1.0, false, &wake_tx);
        let after = rt.current_media_t();
        println!("[REPRO DSP-5] synced to 19.40s -> worker current_media_t={after:.3}s (latched +0.60s ahead)");
        assert!(after >= 19.99);
    }
}
