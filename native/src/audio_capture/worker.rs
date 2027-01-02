//! Capture worker command queue, control handle and event loop.

use super::*;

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

pub(crate) fn should_zero_stale_energy(elapsed_ms: u64) -> bool {
    elapsed_ms >= 200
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
