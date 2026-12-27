import { CornerPosition, ExternalPlaybackState, WallpaperSettings } from '../types/lyrics';

export interface TauriSmtcUpdate {
  title: string;
  artist: string;
  album: string;
  sourceAppId: string;
  state: ExternalPlaybackState;
  position: number;
  duration: number;
  lastUpdatedUnixMs: number;
}

export interface TauriManualLyricsEvent {
  signature: string;
  title: string;
  artist: string;
  duration: number;
  rawLrc: string;
}

export interface TauriOffsetEvent {
  signature: string;
  offsetMs: number;
}

export interface TauriShowcaseEvent {
  action: 'simulate_smtc' | 'play_showcase' | 'resume_smtc';
  trackIndex?: number;
}

export function isTauriEnvironment(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

async function getCore() {
  return import('@tauri-apps/api/core');
}

async function getEvent() {
  return import('@tauri-apps/api/event');
}

export async function tauriInvoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T | null> {
  if (!isTauriEnvironment()) return null;
  try {
    const { invoke } = await getCore();
    return await invoke<T>(cmd, args);
  } catch (err) {
    console.warn(`[tauriBridge] invoke(${cmd}) failed:`, err);
    return null;
  }
}

export async function tauriListen<T>(
  eventName: string,
  handler: (payload: T) => void,
): Promise<() => void> {
  if (!isTauriEnvironment()) return () => {};
  try {
    const { listen } = await getEvent();
    const unlisten = await listen<T>(eventName, (ev) => handler(ev.payload));
    return unlisten;
  } catch (err) {
    console.warn(`[tauriBridge] listen(${eventName}) failed:`, err);
    return () => {};
  }
}

export async function setClickThrough(locked: boolean): Promise<boolean> {
  const res = await tauriInvoke<boolean>('set_click_through', { locked });
  return res ?? locked;
}

export async function getClickThroughState(): Promise<boolean> {
  const res = await tauriInvoke<boolean>('get_click_through');
  return res ?? false;
}

export async function snapToCorner(corner: CornerPosition): Promise<void> {
  await tauriInvoke('snap_to_corner', { corner });
}

export async function setAlwaysOnTop(enabled: boolean): Promise<void> {
  await tauriInvoke('set_always_on_top', { enabled });
}

export async function openSettingsWindow(): Promise<void> {
  await tauriInvoke('open_settings_window');
}

export async function setOverlayVisible(visible: boolean): Promise<void> {
  await tauriInvoke('set_overlay_visible', { visible });
}

export async function sendSmtcControl(action: 'toggle' | 'next' | 'prev'): Promise<void> {
  await tauriInvoke('smtc_media_control', { action });
}

export async function requestSmtcSnapshot(): Promise<TauriSmtcUpdate | null> {
  return tauriInvoke<TauriSmtcUpdate | null>('get_smtc_snapshot');
}

export async function fetchLrclibViaTauri(
  mode: 'get' | 'search',
  params: Record<string, string>,
): Promise<string | null> {
  return tauriInvoke<string>('fetch_lrclib', { mode, params });
}

export async function broadcastSettingsUpdate(settings: WallpaperSettings): Promise<void> {
  await tauriInvoke('broadcast_settings', { settingsJson: JSON.stringify(settings) });
}

export async function broadcastManualLyrics(payload: TauriManualLyricsEvent): Promise<void> {
  await tauriInvoke('broadcast_manual_lyrics', { payloadJson: JSON.stringify(payload) });
}

export async function broadcastOffsetUpdate(payload: TauriOffsetEvent): Promise<void> {
  await tauriInvoke('broadcast_offset', { payloadJson: JSON.stringify(payload) });
}

export async function broadcastShowcaseCommand(payload: TauriShowcaseEvent): Promise<void> {
  await tauriInvoke('broadcast_showcase', { payloadJson: JSON.stringify(payload) });
}

export async function startWindowDragging(): Promise<void> {
  if (!isTauriEnvironment()) return;
  try {
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    await getCurrentWindow().startDragging();
  } catch {
    // Ignore
  }
}
