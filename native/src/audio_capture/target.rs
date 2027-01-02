//! SMTC-to-process session selection and browser process discovery.

use super::*;

pub(crate) struct AudioSessionCandidate {
    pub pid: u32,
    pub exe_name: String,
    pub aumid: Option<String>,
    pub is_active: bool,
}

pub(crate) fn build_supports_process_loopback(build_number: u32) -> bool {
    build_number >= MIN_PROCESS_LOOPBACK_BUILD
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

pub(super) fn is_process_loopback_supported_os() -> bool {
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

pub(super) fn resolve_target_process_pid(smtc_app_id: &str, ext_driving: bool) -> Option<(u32, String)> {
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
