use crate::logger;
use crate::window::WakeSender;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Foundation::{
    AsyncOperationCompletedHandler, AsyncStatus, EventRegistrationToken, IAsyncOperation,
    TypedEventHandler,
};
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionMediaProperties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus, MediaPropertiesChangedEventArgs,
    PlaybackInfoChangedEventArgs, SessionsChangedEventArgs, TimelinePropertiesChangedEventArgs,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

const WINDOWS_TO_UNIX_EPOCH_100NS: i64 = 116_444_736_000_000_000;
const SAFETY_POLL_PLAYING_MS: u64 = 1500;
const SAFETY_POLL_IDLE_MS: u64 = 4000;
const MEDIA_PROPS_TIMEOUT_MS: u64 = 800;
const MANAGER_REQ_TIMEOUT_MS: u64 = 2000;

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
    pub playback_rate: f64,
    pub last_updated_unix_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct SmtcFilterState {
    pub pinned_app: Option<String>,
    pub blocked_apps: Vec<String>,
    pub available_apps: Vec<String>,
}

pub struct SmtcController {
    pub filter: Arc<RwLock<SmtcFilterState>>,
    wake_tx: Sender<()>,
    shutdown: Arc<AtomicBool>,
}

impl SmtcController {
    pub fn notify_filter_changed(&self) {
        let _ = self.wake_tx.send(());
    }

    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
        let _ = self.wake_tx.send(());
    }
}

pub fn friendly_app_label(app_id: &str) -> String {
    let trimmed = app_id.trim();
    if trimmed.is_empty() {
        return "Không rõ".to_string();
    }
    let tail = trimmed
        .rsplit(['\\', '/', '!'])
        .next()
        .unwrap_or(trimmed);
    let cleaned = tail
        .strip_suffix(".exe")
        .or_else(|| tail.strip_suffix(".EXE"))
        .unwrap_or(tail);
    let lower = cleaned.to_ascii_lowercase();
    if lower.contains("spotify") {
        "Spotify".to_string()
    } else if lower.contains("chrome") {
        "Google Chrome".to_string()
    } else if lower.contains("msedge") {
        "Microsoft Edge".to_string()
    } else if lower.contains("firefox") {
        "Firefox".to_string()
    } else if lower.contains("applemusic") || lower.contains("itunes") {
        "Apple Music".to_string()
    } else if lower.contains("foobar") {
        "foobar2000".to_string()
    } else if lower.contains("vlc") {
        "VLC".to_string()
    } else if lower.contains("potplayer") {
        "PotPlayer".to_string()
    } else if lower.contains("discord") {
        "Discord".to_string()
    } else {
        cleaned.chars().take(28).collect()
    }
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

fn is_blocked(app_id: &str, blocked: &[String]) -> bool {
    blocked.iter().any(|b| b.eq_ignore_ascii_case(app_id))
}

fn is_session_playing(sess: &GlobalSystemMediaTransportControlsSession) -> bool {
    sess.GetPlaybackInfo()
        .ok()
        .and_then(|info| info.PlaybackStatus().ok())
        .is_some_and(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
}

/// Event-driven bounded wait on a WinRT `IAsyncOperation<T>` (zero busy-polling!).
fn await_winrt_bounded<T: windows::core::RuntimeType + 'static>(
    op: &IAsyncOperation<T>,
    timeout_ms: u64,
    label: &str,
) -> Option<T> {
    if let Ok(st) = op.Status() {
        if st == AsyncStatus::Completed {
            return op.GetResults().ok();
        }
        if st != AsyncStatus::Started {
            return None;
        }
    }

    let (tx, rx) = mpsc::sync_channel::<()>(1);
    let handler = AsyncOperationCompletedHandler::<T>::new(move |_, _| {
        let _ = tx.try_send(());
        Ok(())
    });
    op.SetCompleted(&handler).ok()?;

    if rx.recv_timeout(Duration::from_millis(timeout_ms)).is_err() {
        logger::log_warn(&format!("SMTC {label} timed out ({timeout_ms}ms)"));
        return None;
    }

    if op.Status().ok()? == AsyncStatus::Completed {
        op.GetResults().ok()
    } else {
        None
    }
}

fn pick_best_session(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
    filter: &Arc<RwLock<SmtcFilterState>>,
) -> Option<GlobalSystemMediaTransportControlsSession> {
    let (pinned, blocked) = {
        let guard = filter.read().ok();
        match guard {
            Some(g) => (g.pinned_app.clone(), g.blocked_apps.clone()),
            None => (None, Vec::new()),
        }
    };

    let mut all_sessions: Vec<(String, GlobalSystemMediaTransportControlsSession)> = Vec::new();
    let mut app_ids: Vec<String> = Vec::new();
    if let Ok(sessions) = manager.GetSessions() {
        let count = sessions.Size().unwrap_or(0);
        for i in 0..count {
            if let Ok(sess) = sessions.GetAt(i) {
                let app_id = sess
                    .SourceAppUserModelId()
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                if !app_id.is_empty() && !app_ids.iter().any(|x| x.eq_ignore_ascii_case(&app_id)) {
                    app_ids.push(app_id.clone());
                }
                all_sessions.push((app_id, sess));
            }
        }
    }

    app_ids.sort_by_key(|a| a.to_ascii_lowercase());
    if let Ok(mut guard) = filter.write() {
        if guard.available_apps != app_ids {
            guard.available_apps = app_ids;
        }
    }

    // 1. If user pinned a specific app, strictly prefer its Playing or active session
    if let Some(ref pin) = pinned {
        if let Some((_, sess)) = all_sessions
            .iter()
            .find(|(id, s)| id.eq_ignore_ascii_case(pin) && is_session_playing(s))
        {
            return Some(sess.clone());
        }
        if let Some((_, sess)) = all_sessions
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(pin))
        {
            return Some(sess.clone());
        }
    }

    // 2. Prefer GetCurrentSession if it is Playing and not blocked
    let current = manager.GetCurrentSession().ok();
    if let Some(ref cur) = current {
        let cur_id = cur
            .SourceAppUserModelId()
            .map(|s| s.to_string())
            .unwrap_or_default();
        if !is_blocked(&cur_id, &blocked) && is_session_playing(cur) {
            return Some(cur.clone());
        }
    }

    // 3. Otherwise pick the first non-blocked Playing session
    for (id, sess) in &all_sessions {
        if !is_blocked(id, &blocked) && is_session_playing(sess) {
            return Some(sess.clone());
        }
    }

    // 4. Fallback to current session if not blocked, else first non-blocked session
    if let Some(cur) = current {
        let cur_id = cur
            .SourceAppUserModelId()
            .map(|s| s.to_string())
            .unwrap_or_default();
        if !is_blocked(&cur_id, &blocked) {
            return Some(cur);
        }
    }

    all_sessions
        .into_iter()
        .find(|(id, _)| !is_blocked(id, &blocked))
        .map(|(_, s)| s)
}

fn try_get_media_properties_bounded(
    session: &GlobalSystemMediaTransportControlsSession,
) -> Option<GlobalSystemMediaTransportControlsSessionMediaProperties> {
    let op = session.TryGetMediaPropertiesAsync().ok()?;
    await_winrt_bounded(&op, MEDIA_PROPS_TIMEOUT_MS, "TryGetMediaPropertiesAsync")
}

fn read_timeline(session: &GlobalSystemMediaTransportControlsSession) -> (f64, f64, i64) {
    match session.GetTimelineProperties() {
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
    }
}

fn read_session_snapshot(
    session: &GlobalSystemMediaTransportControlsSession,
    prev: &Option<SmtcSnapshot>,
    wake_rx: &mpsc::Receiver<()>,
    shutdown: &AtomicBool,
) -> Option<SmtcSnapshot> {
    let props = try_get_media_properties_bounded(session)?;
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

    let playback_info = session.GetPlaybackInfo().ok();
    let status = playback_info
        .as_ref()
        .and_then(|info| info.PlaybackStatus().ok())
        .unwrap_or(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped);

    let playback_rate = playback_info
        .as_ref()
        .and_then(|info| info.PlaybackRate().ok())
        .and_then(|r| r.Value().ok())
        .filter(|&v| v.is_finite() && v > 0.05)
        .map(|v| v.clamp(0.25, 4.0))
        .unwrap_or(1.0);

    let is_playing = status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    let is_stopped =
        !is_playing && status != GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused;

    let (mut position, mut duration, mut last_updated_unix_ms) = read_timeline(session);

    // Interruptible anti-stale timeline debounce on track change:
    // Windows SMTC often updates Title slightly before resetting Position from the previous song.
    // Waiting on `wake_rx` (instead of blocking `thread::sleep`) wakes immediately if WinRT fires
    // `TimelinePropertiesChanged` or shutdown arrives!
    let trimmed_title = title.trim().to_string();
    let trimmed_artist = artist.trim().to_string();
    if let Some(p) = prev {
        let track_changed = p.title != trimmed_title || p.artist != trimmed_artist;
        if track_changed
            && is_playing
            && position > 4.0
            && (position - p.position).abs() < 3.5
            && !shutdown.load(Ordering::Relaxed)
        {
            let _ = wake_rx.recv_timeout(Duration::from_millis(180));
            if shutdown.load(Ordering::Relaxed) {
                return None;
            }
            while wake_rx.try_recv().is_ok() {}
            let (p2, d2, u2) = read_timeline(session);
            position = p2;
            duration = d2;
            last_updated_unix_ms = u2;
        }
    }

    Some(SmtcSnapshot {
        title: trimmed_title,
        artist: trimmed_artist,
        album: album.trim().to_string(),
        source_app_id,
        is_playing,
        is_stopped,
        position,
        duration,
        playback_rate,
        last_updated_unix_ms,
    })
}

fn should_emit(prev: &Option<SmtcSnapshot>, next: &SmtcSnapshot) -> bool {
    let Some(p) = prev else {
        return true;
    };
    p.title != next.title
        || p.artist != next.artist
        || p.source_app_id != next.source_app_id
        || p.is_playing != next.is_playing
        || p.is_stopped != next.is_stopped
        || (p.duration - next.duration).abs() > 0.5
        || (p.position - next.position).abs() > 0.25
        || (p.playback_rate - next.playback_rate).abs() > 0.02
        || (p.last_updated_unix_ms - next.last_updated_unix_ms).abs() > 250
}

struct SessionEventSubscription {
    session: GlobalSystemMediaTransportControlsSession,
    media_tok: Option<EventRegistrationToken>,
    playback_tok: Option<EventRegistrationToken>,
    timeline_tok: Option<EventRegistrationToken>,
}

impl SessionEventSubscription {
    fn subscribe(
        session: GlobalSystemMediaTransportControlsSession,
        wake_tx: &Sender<()>,
    ) -> Self {
        let tx1 = wake_tx.clone();
        let media_tok = session
            .MediaPropertiesChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                MediaPropertiesChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx1.send(());
                Ok(())
            }))
            .ok();

        let tx2 = wake_tx.clone();
        let playback_tok = session
            .PlaybackInfoChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                PlaybackInfoChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx2.send(());
                Ok(())
            }))
            .ok();

        let tx3 = wake_tx.clone();
        let timeline_tok = session
            .TimelinePropertiesChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                TimelinePropertiesChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx3.send(());
                Ok(())
            }))
            .ok();

        Self {
            session,
            media_tok,
            playback_tok,
            timeline_tok,
        }
    }

    fn unsubscribe(self) {
        if let Some(tok) = self.media_tok {
            let _ = self.session.RemoveMediaPropertiesChanged(tok);
        }
        if let Some(tok) = self.playback_tok {
            let _ = self.session.RemovePlaybackInfoChanged(tok);
        }
        if let Some(tok) = self.timeline_tok {
            let _ = self.session.RemoveTimelinePropertiesChanged(tok);
        }
    }
}

struct ManagerEventSubscription {
    manager: GlobalSystemMediaTransportControlsSessionManager,
    sessions_tok: Option<EventRegistrationToken>,
    current_tok: Option<EventRegistrationToken>,
}

impl ManagerEventSubscription {
    fn subscribe(
        manager: GlobalSystemMediaTransportControlsSessionManager,
        wake_tx: &Sender<()>,
    ) -> Self {
        let tx_a = wake_tx.clone();
        let sessions_tok = manager
            .SessionsChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSessionManager,
                SessionsChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx_a.send(());
                Ok(())
            }))
            .ok();

        let tx_b = wake_tx.clone();
        let current_tok = manager
            .CurrentSessionChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSessionManager,
                CurrentSessionChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx_b.send(());
                Ok(())
            }))
            .ok();

        Self {
            manager,
            sessions_tok,
            current_tok,
        }
    }

    fn unsubscribe(self) {
        if let Some(tok) = self.sessions_tok {
            let _ = self.manager.RemoveSessionsChanged(tok);
        }
        if let Some(tok) = self.current_tok {
            let _ = self.manager.RemoveCurrentSessionChanged(tok);
        }
    }
}

pub fn spawn_smtc_watcher(
    tx: WakeSender<SmtcSnapshot>,
    pinned_app: Option<String>,
    blocked_apps: Vec<String>,
) -> SmtcController {
    let filter = Arc::new(RwLock::new(SmtcFilterState {
        pinned_app,
        blocked_apps,
        available_apps: Vec::new(),
    }));
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    let shutdown = Arc::new(AtomicBool::new(false));

    let filter_bg = filter.clone();
    let wake_tx_bg = wake_tx.clone();
    let shutdown_bg = shutdown.clone();

    let _ = std::thread::Builder::new()
        .name("fl-smtc".to_string())
        .stack_size(512 * 1024)
        .spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }

        let mut manager_sub: Option<ManagerEventSubscription> = None;
        let mut active_sub: Option<SessionEventSubscription> = None;
        let mut last_emitted: Option<SmtcSnapshot> = None;
        let mut last_heartbeat = Instant::now();

        while !shutdown_bg.load(Ordering::Relaxed) {
            if manager_sub.is_none() {
                if let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() {
                    if let Some(mgr) =
                        await_winrt_bounded(&op, MANAGER_REQ_TIMEOUT_MS, "RequestAsync")
                    {
                        manager_sub = Some(ManagerEventSubscription::subscribe(mgr, &wake_tx_bg));
                    }
                }
            }

            if let Some(ref msub) = manager_sub {
                let mgr = &msub.manager;
                let picked = pick_best_session(mgr, &filter_bg);

                // Keep WinRT session event subscriptions attached to the currently picked session
                match (&active_sub, &picked) {
                    (Some(sub), Some(sess)) if sub.session == *sess => {}
                    (_, Some(sess)) => {
                        if let Some(old) = active_sub.take() {
                            old.unsubscribe();
                        }
                        active_sub = Some(SessionEventSubscription::subscribe(
                            sess.clone(),
                            &wake_tx_bg,
                        ));
                    }
                    (_, None) => {
                        if let Some(old) = active_sub.take() {
                            old.unsubscribe();
                        }
                    }
                }

                if let Some(snapshot) = picked
                    .and_then(|s| read_session_snapshot(&s, &last_emitted, &wake_rx, &shutdown_bg))
                {
                    let changed = should_emit(&last_emitted, &snapshot);
                    let heartbeat = snapshot.is_playing
                        && last_heartbeat.elapsed() >= Duration::from_millis(2400);
                    if changed || heartbeat {
                        if tx.send(snapshot.clone()).is_err() {
                            break;
                        }
                        last_emitted = Some(snapshot);
                        last_heartbeat = Instant::now();
                    }
                } else if let Some(ref prev) = last_emitted {
                    if !prev.is_stopped {
                        let mut stopped = prev.clone();
                        stopped.is_playing = false;
                        stopped.is_stopped = true;
                        stopped.last_updated_unix_ms = now_unix_ms();
                        if tx.send(stopped.clone()).is_err() {
                            break;
                        }
                        last_emitted = Some(stopped);
                        last_heartbeat = Instant::now();
                    }
                }
            }

            let wait_ms = if last_emitted.as_ref().is_some_and(|s| s.is_playing) {
                SAFETY_POLL_PLAYING_MS
            } else {
                SAFETY_POLL_IDLE_MS
            };

            if wake_rx.recv_timeout(Duration::from_millis(wait_ms)).is_ok() {
                if shutdown_bg.load(Ordering::Relaxed) {
                    break;
                }
                // Coalesce rapid bursts of WinRT events (e.g. MediaProperties + Timeline + PlaybackInfo)
                std::thread::sleep(Duration::from_millis(25));
                while wake_rx.try_recv().is_ok() {}
            }
        }

        if let Some(old) = active_sub.take() {
            old.unsubscribe();
        }
        if let Some(old) = manager_sub.take() {
            old.unsubscribe();
        }
    });

    SmtcController {
        filter,
        wake_tx,
        shutdown,
    }
}

pub fn toggle_play_pause(filter: Arc<RwLock<SmtcFilterState>>) {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        if let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() {
            if let Some(mgr) = await_winrt_bounded(&op, MANAGER_REQ_TIMEOUT_MS, "RequestAsync") {
                if let Some(sess) = pick_best_session(&mgr, &filter) {
                    if let Ok(a) = sess.TryTogglePlayPauseAsync() {
                        let _ = await_winrt_bounded(&a, 800, "TryTogglePlayPauseAsync");
                    }
                }
            }
        }
    });
}
