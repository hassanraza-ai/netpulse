/**
 * IPC layer: listens for daemon events forwarded by the Tauri backend and
 * exposes command sending. Wire shape mirrors netpulse-common protocol.rs:
 *   Event   = { event: "snapshot" | "paused" | "alert" | "hello" | "reply"
 *             | "connections" | "settings" | "history_data", data }
 *   Command = { cmd: "subscribe" | "set_paused" | "kill_process" | ... , data? }
 */
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import {
  netstate,
  pushSnapshot,
  applyTheme,
  type ConnectionInfo,
  type AlertSettings,
  type HistoryData,
  type Alert,
} from "./store.svelte";

export interface NetEvent {
  event:
    | "snapshot"
    | "paused"
    | "alert"
    | "hello"
    | "reply"
    | "connections"
    | "settings"
    | "history_data";
  data: unknown;
}

type CommandObj = Record<string, unknown>;

function command(name: string, data?: unknown): CommandObj {
  return data === undefined ? { cmd: name } : { cmd: name, data };
}

export async function sendCommand(cmd: CommandObj): Promise<string | null> {
  try {
    await invoke("daemon_command", { cmd });
    return null;
  } catch (e) {
    console.warn("daemon_command failed:", e);
    return String(e);
  }
}

export const pause = () => sendCommand(command("set_paused", true));
export const resume = () => sendCommand(command("set_paused", false));
export const killProcess = (pid: number, force: boolean) =>
  sendCommand(command("kill_process", { pid, force }));
export const closeProcessSockets = (pid: number) =>
  sendCommand(command("close_process_sockets", { pid }));
export const queryHistory = (
  since_ts_ms: number,
  until_ts_ms: number,
  granularity: string,
) => sendCommand(command("query_history", { since_ts_ms, until_ts_ms, granularity }));
export const setRetention = (days: number) =>
  sendCommand(command("set_retention", { days }));
export const setMonthlyQuota = (gb: number) =>
  sendCommand(command("set_monthly_quota", { gb }));
export const setAppCap = (name: string, daily_gb: number) =>
  sendCommand(command("set_app_cap", { name, daily_gb }));
export const setSpikeThresholds = (speed_mbps: number, window_mb: number) =>
  sendCommand(command("set_spike_thresholds", { speed_mbps, window_mb }));
export const getSettings = () => sendCommand(command("get_settings"));

/// On-demand hostname resolution for one IP (Tauri backend, cached here).
const dnsCache = new Map<string, string | null>();
export async function resolveHost(ip: string): Promise<string | null> {
  if (dnsCache.has(ip)) return dnsCache.get(ip) ?? null;
  try {
    const name = (await invoke<string | null>("resolve_host", { ip })) ?? null;
    dnsCache.set(ip, name);
    return name;
  } catch {
    dnsCache.set(ip, null);
    return null;
  }
}

export function initIpc(): void {
  applyTheme(netstate.theme); // restore theme before first paint of content

  listen<NetEvent>("netpulse-event", (e) => {
    const ev = e.payload;
    switch (ev.event) {
      case "snapshot":
        pushSnapshot(ev.data as Parameters<typeof pushSnapshot>[0]);
        break;
      case "paused": {
        const d = ev.data as { paused: boolean };
        netstate.paused = d.paused;
        break;
      }
      case "connections":
        netstate.connections = ev.data as ConnectionInfo[];
        break;
      case "settings":
        netstate.settings = ev.data as AlertSettings;
        break;
      case "history_data":
        netstate.history = ev.data as HistoryData;
        break;
      case "alert": {
        const a = ev.data as Alert;
        netstate.alerts = [a, ...netstate.alerts].slice(0, 50);
        notify(a.message);
        break;
      }
      case "hello":
        // Daemon restart: re-acknowledge paused state, re-request settings.
        netstate.paused = (ev.data as { paused: boolean }).paused;
        getSettings();
        break;
      case "reply":
        console.debug("daemon reply:", ev.data);
        break;
    }
  });

  listen<{ connected: boolean }>("netpulse-status", (e) => {
    netstate.connected = e.payload.connected;
  });
}

function notify(message: string): void {
  // Desktop notification through the Notification API — the webview has
  // permission once the tauri notification plugin is configured (phase 6).
  try {
    if ("Notification" in window && Notification.permission === "granted") {
      new Notification("NetPulse", { body: message });
    }
  } catch {
    /* notifications are best-effort */
  }
}

export function requestNotificationPermission(): void {
  try {
    if ("Notification" in window && Notification.permission === "default") {
      void Notification.requestPermission();
    }
  } catch {
    /* ignore */
  }
}
