use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use tauri::AppHandle;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SmtcUpdatePayload {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub source_app_id: String,
    pub state: String, // "playing" | "paused" | "stopped"
    pub position: f64,
    pub duration: f64,
    pub last_updated_unix_ms: i64,
}

pub type SharedSmtcState = Arc<Mutex<Option<SmtcUpdatePayload>>>;

#[cfg(windows)]
mod win_smtc {
    use super::{SharedSmtcState, SmtcUpdatePayload};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tauri::{AppHandle, Emitter};
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession,
        GlobalSystemMediaTransportControlsSessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    /// 100-nanosecond intervals between 1601-01-01 (Windows FILETIME) and 1970-01-01 (Unix epoch)
    const WINDOWS_TO_UNIX_EPOCH_100NS: i64 = 116_444_736_000_000_000;

    fn now_unix_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    fn universal_time_to_unix_ms(universal_time: i64) -> i64 {
        if universal_time > WINDOWS_TO_UNIX_EPOCH_100NS {
            (universal_time - WINDOWS_TO_UNIX_EPOCH_100NS) / 10_000
        } else {
            now_unix_ms()
        }
    }

    fn map_status(status: GlobalSystemMediaTransportControlsSessionPlaybackStatus) -> &'static str {
        match status {
            GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing => "playing",
            GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused => "paused",
            _ => "stopped",
        }
    }

    /// Selects the active playing SMTC session first (avoiding a stale paused browser tab
    /// masking an actively playing Spotify/player session), falling back to GetCurrentSession().
    fn pick_best_session(
        manager: &GlobalSystemMediaTransportControlsSessionManager,
    ) -> Option<GlobalSystemMediaTransportControlsSession> {
        let current = manager.GetCurrentSession().ok();
        if let Some(ref cur) = current {
            if let Ok(info) = cur.GetPlaybackInfo() {
                if let Ok(st) = info.PlaybackStatus() {
                    if st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing {
                        return Some(cur.clone());
                    }
                }
            }
        }

        if let Ok(sessions) = manager.GetSessions() {
            let count = sessions.Size().unwrap_or(0);
            for i in 0..count {
                if let Ok(sess) = sessions.GetAt(i) {
                    if let Ok(info) = sess.GetPlaybackInfo() {
                        if let Ok(st) = info.PlaybackStatus() {
                            if st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing {
                                return Some(sess);
                            }
                        }
                    }
                }
            }
        }

        current
    }

    fn read_session_snapshot(
        session: &GlobalSystemMediaTransportControlsSession,
    ) -> Option<SmtcUpdatePayload> {
        let props = session.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
        let title = props.Title().map(|s| s.to_string()).unwrap_or_default();
        if title.trim().is_empty() {
            return None;
        }
        let artist = props.Artist().map(|s| s.to_string()).unwrap_or_default();
        let album = props.AlbumTitle().map(|s| s.to_string()).unwrap_or_default();
        let source_app_id = session
            .SourceAppUserModelId()
            .map(|s| s.to_string())
            .unwrap_or_default();

        let state = session
            .GetPlaybackInfo()
            .ok()
            .and_then(|info| info.PlaybackStatus().ok())
            .map(map_status)
            .unwrap_or("stopped")
            .to_string();

        let (position, duration, last_updated_unix_ms) = match session.GetTimelineProperties() {
            Ok(tl) => {
                let pos_100ns = tl.Position().map(|t| t.Duration).unwrap_or(0);
                let start_100ns = tl.StartTime().map(|t| t.Duration).unwrap_or(0);
                let end_100ns = tl.EndTime().map(|t| t.Duration).unwrap_or(0);
                let updated_100ns = tl.LastUpdatedTime().map(|d| d.UniversalTime).unwrap_or(0);

                let pos_sec = ((pos_100ns - start_100ns).max(0) as f64) / 10_000_000.0;
                let dur_sec = ((end_100ns - start_100ns).max(0) as f64) / 10_000_000.0;
                let updated_ms = universal_time_to_unix_ms(updated_100ns);
                (pos_sec, dur_sec, updated_ms)
            }
            Err(_) => (0.0, 0.0, now_unix_ms()),
        };

        Some(SmtcUpdatePayload {
            title: title.trim().to_string(),
            artist: artist.trim().to_string(),
            album: album.trim().to_string(),
            source_app_id,
            state,
            position,
            duration,
            last_updated_unix_ms,
        })
    }

    fn should_emit(prev: &Option<SmtcUpdatePayload>, next: &SmtcUpdatePayload) -> bool {
        let Some(p) = prev else {
            return true;
        };
        if p.title != next.title
            || p.artist != next.artist
            || p.state != next.state
            || p.source_app_id != next.source_app_id
            || (p.duration - next.duration).abs() > 0.5
            || (p.position - next.position).abs() > 0.25
            || (p.last_updated_unix_ms - next.last_updated_unix_ms).abs() > 250
        {
            return true;
        }
        false
    }

    pub fn spawn_watcher(app: AppHandle, shared: SharedSmtcState) {
        std::thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }

            let mut manager_opt: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
            let mut last_emitted: Option<SmtcUpdatePayload> = None;
            let mut ticks_since_emit: u32 = 0;

            loop {
                if manager_opt.is_none() {
                    if let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                    {
                        if let Ok(mgr) = op.get() {
                            manager_opt = Some(mgr);
                        }
                    }
                }

                if let Some(ref mgr) = manager_opt {
                    if let Some(session) = pick_best_session(mgr) {
                        if let Some(snapshot) = read_session_snapshot(&session) {
                            let changed = should_emit(&last_emitted, &snapshot);
                            // Also emit a gentle heartbeat every ~2.5s while playing so interpolated clock stays locked
                            let heartbeat = snapshot.state == "playing" && ticks_since_emit >= 6;
                            if changed || heartbeat {
                                if let Ok(mut guard) = shared.lock() {
                                    *guard = Some(snapshot.clone());
                                }
                                let _ = app.emit("smtc://update", &snapshot);
                                last_emitted = Some(snapshot);
                                ticks_since_emit = 0;
                            } else {
                                ticks_since_emit += 1;
                            }
                        }
                    } else if let Some(ref prev) = last_emitted {
                        if prev.state != "stopped" {
                            let mut stopped = prev.clone();
                            stopped.state = "stopped".to_string();
                            stopped.last_updated_unix_ms = now_unix_ms();
                            if let Ok(mut guard) = shared.lock() {
                                *guard = Some(stopped.clone());
                            }
                            let _ = app.emit("smtc://update", &stopped);
                            last_emitted = Some(stopped);
                            ticks_since_emit = 0;
                        }
                    }
                }

                // 400ms poll interval keeps CPU near 0% while catching play/pause/seek promptly
                std::thread::sleep(Duration::from_millis(400));
            }
        });
    }

    pub fn send_media_control(action: &str) -> Result<(), String> {
        let action_owned = action.to_string();
        std::thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() else {
                return;
            };
            let Ok(mgr) = op.get() else { return };
            let Some(session) = pick_best_session(&mgr) else {
                return;
            };
            match action_owned.as_str() {
                "toggle" => {
                    if let Ok(a) = session.TryTogglePlayPauseAsync() {
                        let _ = a.get();
                    }
                }
                "next" => {
                    if let Ok(a) = session.TrySkipNextAsync() {
                        let _ = a.get();
                    }
                }
                "prev" => {
                    if let Ok(a) = session.TrySkipPreviousAsync() {
                        let _ = a.get();
                    }
                }
                _ => {}
            }
        });
        Ok(())
    }
}

pub fn start_smtc_watcher(app: AppHandle, shared: SharedSmtcState) {
    #[cfg(windows)]
    {
        win_smtc::spawn_watcher(app, shared);
    }
    #[cfg(not(windows))]
    {
        let _ = (app, shared);
    }
}

pub fn control_smtc(action: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        win_smtc::send_media_control(action)
    }
    #[cfg(not(windows))]
    {
        let _ = action;
        Ok(())
    }
}
