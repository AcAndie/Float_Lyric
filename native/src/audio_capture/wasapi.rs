//! Win32 handles, COM activation and WASAPI process-loopback resources.

use super::*;

pub(super) struct ComMtaGuard(pub(super) bool);
impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

pub(super) struct OwnedHandle(pub(super) HANDLE);
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    pub(super) fn create_event(manual_reset: bool) -> Option<Self> {
        let h = unsafe { CreateEventW(None, manual_reset, false, PCWSTR::null()) }.ok()?;
        Some(Self(h))
    }

    pub(super) fn signal(&self) {
        unsafe {
            let _ = SetEvent(self.0);
        }
    }

    pub(super) fn raw(&self) -> HANDLE {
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

pub(super) fn open_process_sync_handle(pid: u32) -> Option<OwnedHandle> {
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

pub(super) struct ActiveCapture {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    pub(super) cap_event: OwnedHandle,
    pub(super) proc_handle: Option<OwnedHandle>,
    pub(super) last_packet_at: Instant,
    pub(super) pid: u32,
    pub(super) app_label: String,
}

impl Drop for ActiveCapture {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

pub(super) fn open_process_loopback_capture(pid: u32, app_label: String) -> Result<ActiveCapture, String> {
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

pub(super) fn drain_capture_packets(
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
