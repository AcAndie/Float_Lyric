use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::UnboundedSender;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

const WINDOWS_TO_UNIX_EPOCH_100NS: i64 = 116_444_736_000_000_000;

#[derive(Debug, Clone, PartialEq)]
pub struct SmtcSnapshot {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub source_app_id: String,
    pub is_playing: bool,
    pub is_stopped: bool,
    pub position: f64,
    pub duration: f64,
    pub last_updated_unix_ms: i64,
}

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
) -> Option<SmtcSnapshot> {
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

    let status = session
        .GetPlaybackInfo()
        .ok()
        .and_then(|info| info.PlaybackStatus().ok())
        .unwrap_or(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped);

    let is_playing = status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    let is_stopped = !is_playing && status != GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused;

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

    Some(SmtcSnapshot {
        title: title.trim().to_string(),
        artist: artist.trim().to_string(),
        album: album.trim().to_string(),
        source_app_id,
        is_playing,
        is_stopped,
        position,
        duration,
        last_updated_unix_ms,
    })
}

fn should_emit(prev: &Option<SmtcSnapshot>, next: &SmtcSnapshot) -> bool {
    let Some(p) = prev else {
        return true;
    };
    p.title != next.title
        || p.artist != next.artist
        || p.is_playing != next.is_playing
        || p.is_stopped != next.is_stopped
        || (p.duration - next.duration).abs() > 0.5
        || (p.position - next.position).abs() > 0.25
        || (p.last_updated_unix_ms - next.last_updated_unix_ms).abs() > 250
}

pub fn spawn_smtc_watcher(tx: UnboundedSender<SmtcSnapshot>) {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }

        let mut manager_opt: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
        let mut last_emitted: Option<SmtcSnapshot> = None;
        let mut ticks_since_emit: u32 = 0;

        loop {
            if manager_opt.is_none() {
                if let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() {
                    if let Ok(mgr) = op.get() {
                        manager_opt = Some(mgr);
                    }
                }
            }

            if let Some(ref mgr) = manager_opt {
                if let Some(snapshot) = pick_best_session(mgr).and_then(|s| read_session_snapshot(&s)) {
                    let changed = should_emit(&last_emitted, &snapshot);
                    let heartbeat = snapshot.is_playing && ticks_since_emit >= 6;
                    if changed || heartbeat {
                        let _ = tx.send(snapshot.clone());
                        last_emitted = Some(snapshot);
                        ticks_since_emit = 0;
                    } else {
                        ticks_since_emit += 1;
                    }
                } else if let Some(ref prev) = last_emitted {
                    if !prev.is_stopped {
                        let mut stopped = prev.clone();
                        stopped.is_playing = false;
                        stopped.is_stopped = true;
                        stopped.last_updated_unix_ms = now_unix_ms();
                        let _ = tx.send(stopped.clone());
                        last_emitted = Some(stopped);
                        ticks_since_emit = 0;
                    }
                }
            }

            std::thread::sleep(Duration::from_millis(400));
        }
    });
}

pub fn toggle_play_pause() {
    std::thread::spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        if let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() {
            if let Ok(mgr) = op.get() {
                if let Some(sess) = pick_best_session(&mgr) {
                    if let Ok(a) = sess.TryTogglePlayPauseAsync() {
                        let _ = a.get();
                    }
                }
            }
        }
    });
}
