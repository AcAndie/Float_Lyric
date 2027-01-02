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
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

const WINDOWS_TO_UNIX_EPOCH_100NS: i64 = 116_444_736_000_000_000;
const SAFETY_POLL_PLAYING_MS: u64 = 1500;
const SAFETY_POLL_IDLE_MS: u64 = 4000;
const SAFETY_POLL_TRANSIENT_MS: u64 = 500;
const TRANSIENT_STOP_MIN_SKIPS: u8 = 3;
const TRANSIENT_STOP_MIN_ELAPSED: Duration = Duration::from_millis(1500);
const MEDIA_PROPS_TIMEOUT_MS: u64 = 800;
const MANAGER_REQ_TIMEOUT_MS: u64 = 2000;

/// Tracks transient `Changing` / `Opened` / missing-property states so a rapid burst of WinRT
/// wakes (~70ms) never triggers a false `is_stopped`, while a genuinely stopped session clears
/// promptly once both minimum skip count AND minimum wall-clock duration have elapsed.
#[derive(Debug, Default)]
struct TransientSkipTracker {
    count: u8,
    first_at: Option<Instant>,
}

impl TransientSkipTracker {
    fn reset(&mut self) {
        self.count = 0;
        self.first_at = None;
    }

    fn is_pending(&self) -> bool {
        self.count > 0
    }

    fn record(&mut self, now: Instant) -> bool {
        self.count = self.count.saturating_add(1);
        let first = *self.first_at.get_or_insert(now);
        self.count >= TRANSIENT_STOP_MIN_SKIPS
            && now.saturating_duration_since(first) >= TRANSIENT_STOP_MIN_ELAPSED
    }
}

/// Waits the full anti-stale debounce window (`wait_dur`) even when intermediate WinRT `Wake`
/// bursts arrive, preserving `TogglePlayPause` requests and aborting immediately on `shutdown`.
/// Returns `true` if at least one `Wake` arrived during the window (signaling that media
/// properties may have advanced again on rapid track skips A -> B -> C).
fn wait_anti_stale_debounce(
    cmd_rx: &mpsc::Receiver<SmtcCommand>,
    wait_dur: Duration,
    pending_toggle: &mut bool,
    shutdown: &AtomicBool,
) -> bool {
    let deadline = Instant::now() + wait_dur;
    let mut saw_wake = false;
    loop {
        if shutdown.load(Ordering::Relaxed) {
            return saw_wake;
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        match cmd_rx.recv_timeout(remaining) {
            Ok(SmtcCommand::TogglePlayPause) => *pending_toggle = true,
            Ok(SmtcCommand::Wake) => saw_wake = true,
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => return saw_wake,
        }
    }
    saw_wake
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SmtcCommand {
    Wake,
    TogglePlayPause,
}

pub struct SmtcController {
    pub filter: Arc<RwLock<SmtcFilterState>>,
    cmd_tx: Sender<SmtcCommand>,
    shutdown: Arc<AtomicBool>,
}

impl SmtcController {
    pub fn notify_filter_changed(&self) {
        let _ = self.cmd_tx.send(SmtcCommand::Wake);
    }

    pub fn notify_resume(&self) {
        let _ = self.cmd_tx.send(SmtcCommand::Wake);
    }

    /// Sends Play/Pause toggle over the existing `fl-smtc` watcher thread (zero OS thread-per-click).
    pub fn toggle_play_pause(&self) {
        let _ = self.cmd_tx.send(SmtcCommand::TogglePlayPause);
    }

    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
        let _ = self.cmd_tx.send(SmtcCommand::Wake);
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
    } else if lower.contains("brave") {
        "Brave".to_string()
    } else if lower.contains("opera") {
        "Opera".to_string()
    } else if lower.contains("vivaldi") {
        "Vivaldi".to_string()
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

/// Converts WinRT `DateTime.UniversalTime` (100ns ticks since 1601) to Unix ms.
/// Returns `0` when the player did not report a valid timestamp (NEVER synthesizes `now_unix_ms()`,
/// which would cause `should_emit` to re-emit every 1.5s and snap `MediaClock` back to `0:00`).
fn universal_time_to_unix_ms(universal_time: i64) -> i64 {
    if universal_time > WINDOWS_TO_UNIX_EPOCH_100NS {
        (universal_time - WINDOWS_TO_UNIX_EPOCH_100NS) / 10_000
    } else {
        0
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
) -> Result<Option<GlobalSystemMediaTransportControlsSession>, ()> {
    let (pinned, blocked) = {
        let guard = filter.read().ok();
        match guard {
            Some(g) => (g.pinned_app.clone(), g.blocked_apps.clone()),
            None => (None, Vec::new()),
        }
    };

    let mut all_sessions: Vec<(String, GlobalSystemMediaTransportControlsSession)> = Vec::new();
    let mut app_ids: Vec<String> = Vec::new();
    let sessions = manager.GetSessions().map_err(|_| ())?;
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
            return Ok(Some(sess.clone()));
        }
        if let Some((_, sess)) = all_sessions
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(pin))
        {
            return Ok(Some(sess.clone()));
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
            return Ok(Some(cur.clone()));
        }
    }

    // 3. Otherwise pick the first non-blocked Playing session
    for (id, sess) in &all_sessions {
        if !is_blocked(id, &blocked) && is_session_playing(sess) {
            return Ok(Some(sess.clone()));
        }
    }

    // 4. Fallback to current session if not blocked, else first non-blocked session
    if let Some(cur) = current {
        let cur_id = cur
            .SourceAppUserModelId()
            .map(|s| s.to_string())
            .unwrap_or_default();
        if !is_blocked(&cur_id, &blocked) {
            return Ok(Some(cur));
        }
    }

    Ok(all_sessions
        .into_iter()
        .find(|(id, _)| !is_blocked(id, &blocked))
        .map(|(_, s)| s))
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

            let pos_sec = (pos_100ns.saturating_sub(start_100ns).max(0) as f64) / 10_000_000.0;
            let dur_sec = (end_100ns.saturating_sub(start_100ns).max(0) as f64) / 10_000_000.0;
            let updated_ms = universal_time_to_unix_ms(updated_100ns);
            (pos_sec, dur_sec, updated_ms)
        }
        Err(_) => (0.0, 0.0, 0),
    }
}

enum SessionRead {
    Snapshot(SmtcSnapshot),
    TransientSkip,
}

fn is_near_stale_prev_position(prev: &SmtcSnapshot, new_pos: f64, now_ms: i64) -> bool {
    if new_pos <= 4.0 {
        return false;
    }
    if (new_pos - prev.position).abs() < 3.5 {
        return true;
    }
    if prev.is_playing && prev.last_updated_unix_ms > 0 {
        let elapsed = ((now_ms - prev.last_updated_unix_ms).max(0) as f64) / 1000.0;
        let extrap = prev.position + elapsed * prev.playback_rate;
        if (new_pos - extrap).abs() < 6.0 {
            return true;
        }
    }
    false
}

fn read_session_snapshot(
    session: &GlobalSystemMediaTransportControlsSession,
    prev: &Option<SmtcSnapshot>,
    cmd_rx: &mpsc::Receiver<SmtcCommand>,
    pending_toggle: &mut bool,
    shutdown: &AtomicBool,
) -> SessionRead {
    let playback_info = session.GetPlaybackInfo().ok();
    let status = playback_info
        .as_ref()
        .and_then(|info| info.PlaybackStatus().ok())
        .unwrap_or(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped);

    // Do not flash blank/stopped during mid-track `Changing` or `Opened` transitions
    if status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Changing
        || status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Opened
    {
        return SessionRead::TransientSkip;
    }

    let Some(props) = try_get_media_properties_bounded(session) else {
        return SessionRead::TransientSkip;
    };
    let title = props.Title().map(|s| s.to_string()).unwrap_or_default();
    if title.trim().is_empty() {
        return SessionRead::TransientSkip;
    }
    let artist = props.Artist().map(|s| s.to_string()).unwrap_or_default();
    let album = props.AlbumTitle().map(|s| s.to_string()).unwrap_or_default();
    let source_app_id = session
        .SourceAppUserModelId()
        .map(|s| s.to_string())
        .unwrap_or_default();

    let mut playback_rate = playback_info
        .as_ref()
        .and_then(|info| info.PlaybackRate().ok())
        .and_then(|r| r.Value().ok())
        .filter(|&v| v.is_finite() && v > 0.05)
        .map(|v| v.clamp(0.25, 4.0))
        .unwrap_or(1.0);

    let mut is_playing = status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    let mut is_stopped =
        !is_playing && status != GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused;

    let (mut position, mut duration, mut last_updated_unix_ms) = read_timeline(session);

    // Interruptible anti-stale timeline debounce on track change (compares against BOTH raw
    // and time-extrapolated previous position so Chrome's stale end-of-song position is caught!).
    // Waits the FULL 180ms despite WinRT Wake bursts, and re-reads media properties if another
    // track change arrived during the window (rapid A -> B -> C skips).
    let mut trimmed_title = title.trim().to_string();
    let mut trimmed_artist = artist.trim().to_string();
    let mut trimmed_album = album.trim().to_string();
    if let Some(p) = prev {
        let track_changed = p.title != trimmed_title || p.artist != trimmed_artist;
        if track_changed
            && is_playing
            && is_near_stale_prev_position(p, position, now_unix_ms())
            && !shutdown.load(Ordering::Relaxed)
        {
            let saw_wake = wait_anti_stale_debounce(
                cmd_rx,
                Duration::from_millis(180),
                pending_toggle,
                shutdown,
            );
            if shutdown.load(Ordering::Relaxed) {
                return SessionRead::TransientSkip;
            }
            if saw_wake {
                if let Ok(info2) = session.GetPlaybackInfo() {
                    if let Ok(st2) = info2.PlaybackStatus() {
                        if st2 == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Changing
                            || st2 == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Opened
                        {
                            return SessionRead::TransientSkip;
                        }
                        is_playing =
                            st2 == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
                        is_stopped = !is_playing
                            && st2
                                != GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused;
                    }
                    if let Some(r2) = info2
                        .PlaybackRate()
                        .ok()
                        .and_then(|r| r.Value().ok())
                        .filter(|&v| v.is_finite() && v > 0.05)
                    {
                        playback_rate = r2.clamp(0.25, 4.0);
                    }
                }
                if let Some(props2) = try_get_media_properties_bounded(session) {
                    let t2 = props2
                        .Title()
                        .map(|s| s.to_string())
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    if !t2.is_empty() {
                        trimmed_title = t2;
                        trimmed_artist = props2
                            .Artist()
                            .map(|s| s.to_string())
                            .unwrap_or_default()
                            .trim()
                            .to_string();
                        trimmed_album = props2
                            .AlbumTitle()
                            .map(|s| s.to_string())
                            .unwrap_or_default()
                            .trim()
                            .to_string();
                    }
                }
            }
            let (p2, d2, u2) = read_timeline(session);
            position = p2;
            duration = d2;
            last_updated_unix_ms = u2;
        }
    }

    SessionRead::Snapshot(SmtcSnapshot {
        title: trimmed_title,
        artist: trimmed_artist,
        album: trimmed_album,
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
        cmd_tx: &Sender<SmtcCommand>,
    ) -> Self {
        let tx1 = cmd_tx.clone();
        let media_tok = session
            .MediaPropertiesChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                MediaPropertiesChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx1.send(SmtcCommand::Wake);
                Ok(())
            }))
            .ok();

        let tx2 = cmd_tx.clone();
        let playback_tok = session
            .PlaybackInfoChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                PlaybackInfoChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx2.send(SmtcCommand::Wake);
                Ok(())
            }))
            .ok();

        let tx3 = cmd_tx.clone();
        let timeline_tok = session
            .TimelinePropertiesChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                TimelinePropertiesChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx3.send(SmtcCommand::Wake);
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
        cmd_tx: &Sender<SmtcCommand>,
    ) -> Self {
        let tx_a = cmd_tx.clone();
        let sessions_tok = manager
            .SessionsChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSessionManager,
                SessionsChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx_a.send(SmtcCommand::Wake);
                Ok(())
            }))
            .ok();

        let tx_b = cmd_tx.clone();
        let current_tok = manager
            .CurrentSessionChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSessionManager,
                CurrentSessionChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx_b.send(SmtcCommand::Wake);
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
    let (cmd_tx, cmd_rx) = mpsc::channel::<SmtcCommand>();
    let shutdown = Arc::new(AtomicBool::new(false));

    let filter_bg = filter.clone();
    let cmd_tx_bg = cmd_tx.clone();
    let shutdown_bg = shutdown.clone();

    let _ = std::thread::Builder::new()
        .name("fl-smtc".to_string())
        .stack_size(512 * 1024)
        .spawn(move || {
        let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };

        let mut manager_sub: Option<ManagerEventSubscription> = None;
        let mut active_sub: Option<SessionEventSubscription> = None;
        let mut last_emitted: Option<SmtcSnapshot> = None;
        let mut last_heartbeat = Instant::now();
        let mut skip_tracker = TransientSkipTracker::default();
        let mut pending_toggle = false;

        while !shutdown_bg.load(Ordering::Relaxed) {
            if manager_sub.is_none() {
                if let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() {
                    if let Some(mgr) =
                        await_winrt_bounded(&op, MANAGER_REQ_TIMEOUT_MS, "RequestAsync")
                    {
                        manager_sub = Some(ManagerEventSubscription::subscribe(mgr, &cmd_tx_bg));
                    }
                }
            }

            let mut reset_manager = false;
            if let Some(ref msub) = manager_sub {
                let mgr = &msub.manager;
                match pick_best_session(mgr, &filter_bg) {
                    Err(()) => {
                        // SessionManager RPC disconnected (e.g. Audio/Explorer service restart) -> recreate
                        logger::log_warn("SMTC SessionManager disconnected; re-initializing");
                        reset_manager = true;
                    }
                    Ok(picked) => {
                        if pending_toggle {
                            pending_toggle = false;
                            if let Some(ref sess) = picked {
                                if let Ok(a) = sess.TryTogglePlayPauseAsync() {
                                    let _ = await_winrt_bounded(&a, 800, "TryTogglePlayPauseAsync");
                                }
                            }
                        }

                        // Keep WinRT session event subscriptions attached to the currently picked session
                        match (&active_sub, &picked) {
                            (Some(sub), Some(sess)) if sub.session == *sess => {}
                            (_, Some(sess)) => {
                                if let Some(old) = active_sub.take() {
                                    old.unsubscribe();
                                }
                                active_sub = Some(SessionEventSubscription::subscribe(
                                    sess.clone(),
                                    &cmd_tx_bg,
                                ));
                            }
                            (_, None) => {
                                if let Some(old) = active_sub.take() {
                                    old.unsubscribe();
                                }
                            }
                        }

                        match picked.map(|s| {
                            read_session_snapshot(
                                &s,
                                &last_emitted,
                                &cmd_rx,
                                &mut pending_toggle,
                                &shutdown_bg,
                            )
                        }) {
                            Some(SessionRead::Snapshot(snapshot)) => {
                                skip_tracker.reset();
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
                            }
                            Some(SessionRead::TransientSkip) => {
                                // Only emit stopped if media properties stay unavailable across
                                // >= 3 polls AND >= 1.5s elapsed (rapid WinRT wake bursts never flash stop).
                                if skip_tracker.record(Instant::now()) {
                                    if let Some(ref prev) = last_emitted {
                                        if !prev.is_stopped {
                                            let mut stopped = prev.clone();
                                            stopped.is_playing = false;
                                            stopped.is_stopped = true;
                                            stopped.last_updated_unix_ms = 0;
                                            if tx.send(stopped.clone()).is_err() {
                                                break;
                                            }
                                            last_emitted = Some(stopped);
                                            last_heartbeat = Instant::now();
                                        }
                                    }
                                }
                            }
                            None => {
                                skip_tracker.reset();
                                if let Some(ref prev) = last_emitted {
                                    if !prev.is_stopped {
                                        let mut stopped = prev.clone();
                                        stopped.is_playing = false;
                                        stopped.is_stopped = true;
                                        stopped.last_updated_unix_ms = 0;
                                        if tx.send(stopped.clone()).is_err() {
                                            break;
                                        }
                                        last_emitted = Some(stopped);
                                        last_heartbeat = Instant::now();
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if reset_manager {
                if let Some(old) = active_sub.take() {
                    old.unsubscribe();
                }
                if let Some(old) = manager_sub.take() {
                    old.unsubscribe();
                }
            }

            if !pending_toggle {
                let wait_ms = if skip_tracker.is_pending() {
                    SAFETY_POLL_TRANSIENT_MS
                } else if last_emitted.as_ref().is_some_and(|s| s.is_playing) {
                    SAFETY_POLL_PLAYING_MS
                } else {
                    SAFETY_POLL_IDLE_MS
                };

                if let Ok(cmd) = cmd_rx.recv_timeout(Duration::from_millis(wait_ms)) {
                    if shutdown_bg.load(Ordering::Relaxed) {
                        break;
                    }
                    if cmd == SmtcCommand::TogglePlayPause {
                        pending_toggle = true;
                    } else {
                        // Coalesce rapid bursts of WinRT events (e.g. MediaProperties + Timeline + PlaybackInfo)
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    while let Ok(more) = cmd_rx.try_recv() {
                        if more == SmtcCommand::TogglePlayPause {
                            pending_toggle = true;
                        }
                    }
                }
            }
        }

        if let Some(old) = active_sub.take() {
            old.unsubscribe();
        }
        if let Some(old) = manager_sub.take() {
            old.unsubscribe();
        }
        if com_ok {
            unsafe {
                CoUninitialize();
            }
        }
    });

    SmtcController {
        filter,
        cmd_tx,
        shutdown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_smtc_zero_timestamp_labels_and_stale_extrapolation() {
        // Missing/zero WinRT LastUpdatedTime MUST return 0 (never synthesize now_unix_ms!)
        assert_eq!(universal_time_to_unix_ms(0), 0);
        assert_eq!(universal_time_to_unix_ms(WINDOWS_TO_UNIX_EPOCH_100NS), 0);
        assert_eq!(
            universal_time_to_unix_ms(WINDOWS_TO_UNIX_EPOCH_100NS + 10_000_000),
            1000
        );

        let snap = SmtcSnapshot {
            title: "Song A".into(),
            artist: "Artist".into(),
            album: String::new(),
            source_app_id: "Chrome.exe".into(),
            is_playing: true,
            is_stopped: false,
            position: 0.0,
            duration: 210.0,
            playback_rate: 1.0,
            last_updated_unix_ms: 0,
        };
        assert!(!should_emit(&Some(snap.clone()), &snap));

        // Chrome played 180s without updating tl.Position -> track 2 stale 180s MUST trigger debounce!
        let prev_chrome = SmtcSnapshot {
            position: 0.0,
            last_updated_unix_ms: 1_000_000,
            ..snap
        };
        assert!(is_near_stale_prev_position(&prev_chrome, 180.0, 1_180_000));
        assert!(!is_near_stale_prev_position(&prev_chrome, 1.5, 1_180_000));

        assert_eq!(friendly_app_label("Spotify.exe"), "Spotify");
        assert_eq!(friendly_app_label("C:\\App\\msedge.exe"), "Microsoft Edge");
        assert_eq!(friendly_app_label("brave.exe"), "Brave");
        assert_eq!(friendly_app_label("opera.exe"), "Opera");
        assert_eq!(friendly_app_label("vivaldi.exe"), "Vivaldi");
        assert!(is_blocked("Spotify.EXE", &["spotify.exe".into()]));
    }

    #[test]
    fn test_smtc_should_emit_on_track_and_state_changes_without_timeline() {
        let base = SmtcSnapshot {
            title: "Track One".into(),
            artist: "Singer".into(),
            album: String::new(),
            source_app_id: "Spotify.exe".into(),
            is_playing: true,
            is_stopped: false,
            position: 0.0,
            duration: 200.0,
            playback_rate: 1.0,
            last_updated_unix_ms: 0,
        };
        // First snapshot always emits
        assert!(should_emit(&None, &base));
        // Repeated identical poll with zero timestamp does NOT re-emit (stops 0:00 snap loop)
        assert!(!should_emit(&Some(base.clone()), &base));
        // Track change emits even when timeline timestamp is 0
        let next_track = SmtcSnapshot {
            title: "Track Two".into(),
            ..base.clone()
        };
        assert!(should_emit(&Some(base.clone()), &next_track));
        // Pause / stop transitions emit even when timeline timestamp is 0
        let paused = SmtcSnapshot {
            is_playing: false,
            ..base.clone()
        };
        assert!(should_emit(&Some(base.clone()), &paused));
        let stopped = SmtcSnapshot {
            is_playing: false,
            is_stopped: true,
            ..base.clone()
        };
        assert!(should_emit(&Some(base), &stopped));
    }

    #[test]
    fn test_wait_anti_stale_debounce_waits_full_duration_despite_wake_burst() {
        let (tx, rx) = mpsc::channel();
        let shutdown = AtomicBool::new(false);
        let mut pending_toggle = false;

        // Pre-queue a burst of Wake events + a TogglePlayPause (simulates WinRT event burst at t=2ms)
        tx.send(SmtcCommand::Wake).unwrap();
        tx.send(SmtcCommand::TogglePlayPause).unwrap();
        tx.send(SmtcCommand::Wake).unwrap();

        let started = Instant::now();
        let saw_wake =
            wait_anti_stale_debounce(&rx, Duration::from_millis(60), &mut pending_toggle, &shutdown);
        let elapsed = started.elapsed();

        assert!(saw_wake, "Wake burst during debounce must be reported so caller refreshes media props");
        assert!(pending_toggle, "TogglePlayPause arriving during debounce must be preserved");
        assert!(
            elapsed >= Duration::from_millis(45),
            "Debounce must wait full window despite Wake burst, exited after {elapsed:?}"
        );

        // Shutdown flag aborts debounce immediately without waiting
        let shutdown_now = AtomicBool::new(true);
        let t0 = Instant::now();
        let _ = wait_anti_stale_debounce(
            &rx,
            Duration::from_millis(200),
            &mut pending_toggle,
            &shutdown_now,
        );
        assert!(t0.elapsed() < Duration::from_millis(40));
    }

    #[test]
    fn test_transient_skip_tracker_requires_elapsed_time_not_rapid_wakes() {
        let mut tracker = TransientSkipTracker::default();
        let t0 = Instant::now();

        // 3 rapid WinRT wakes within 75ms MUST NOT trigger is_stopped
        assert!(!tracker.record(t0));
        assert!(!tracker.record(t0 + Duration::from_millis(30)));
        assert!(!tracker.record(t0 + Duration::from_millis(75)));
        assert!(!tracker.record(t0 + Duration::from_millis(500)));
        assert!(tracker.is_pending());

        // Once >= 1500ms has elapsed with >= 3 skips, emits stopped cleanly
        assert!(tracker.record(t0 + Duration::from_millis(1500)));

        // Valid snapshot resets tracker
        tracker.reset();
        assert!(!tracker.is_pending());
        assert!(!tracker.record(t0 + Duration::from_millis(2000)));
        assert!(!tracker.record(t0 + Duration::from_millis(3600))); // only 2 skips so far
        assert!(tracker.record(t0 + Duration::from_millis(3700))); // 3 skips & >= 1500ms elapsed
    }
}
